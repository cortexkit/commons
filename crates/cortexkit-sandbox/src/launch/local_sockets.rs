//! Carries out selected system calls in the target's confinement domain.
//!
//! Landlock can't refuse a connection by the path of the socket, and a socket is
//! enough to leave the sandbox: a user's systemd starts any program that it is
//! asked for. So the launcher splits up into three processes, one the parent of
//! the next: the launcher itself, which the caller knows, a service, and the
//! command. A system call filter sends every `connect` of the command to the
//! service, which carries it out if the socket is in the list.
//! The same service can protect directory entries from deletion with either
//! Linux backend, even when it isn't guarding local sockets.
//!
//! Where the service couldn't look at the command, the command stays the process
//! that the caller started, and its filter refuses Unix sockets altogether.

use super::bubblewrap::handoff::{close_kept, exit_with_status, ReplacedSignal};
use super::{
    fds, landlock_backend, landlock_error, LaunchArgs, LaunchEvent, LaunchHooks, Rejected,
};
use crate::profile::SocketPlaces;
use crate::{DeleteRule, SandboxOptionalRules};
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

mod announce;
mod connect;
mod delete;
mod delete_pool;
mod filter;
mod handed;
mod kernel;
mod lookup;
mod moved_sockets;
mod process_info;
mod service;
mod session_sockets;
mod socket_diag;

use kernel::check;
use moved_sockets::MovedSockets;
use service::{Service, Wakers};
use session_sockets::SessionSockets;

const PTRACE_SCOPE: &str = "/proc/sys/kernel/yama/ptrace_scope";

/// The rule, read before Landlock applies: it can deny the paths used here.
pub(super) struct LocalSockets {
    rules: Option<connect::Rules>,
    deletes: Option<delete::Deletes>,
    null: File,
    served: bool,
}

/// What is left to do in the process that becomes the command.
pub(super) enum InCommand {
    Closed,
    Served {
        service: OwnedFd,
        sockets: bool,
        deletes: bool,
    },
}

fn refused(error: impl std::fmt::Display) -> Rejected {
    Rejected::rule(format!("cannot limit local sockets: {error}"))
}

/// Yama is the kernel's module that limits who may read another process's memory
/// and descriptors. With setting 2 only an administrator may, and with 3 nobody.
/// Without Yama a parent may, as with setting 0 or 1.
fn service_can_look(ptrace_scope: Option<&str>) -> bool {
    !matches!(ptrace_scope.map(str::trim), Some("2" | "3"))
}

pub(super) fn service_available() -> bool {
    service_can_look(std::fs::read_to_string(PTRACE_SCOPE).ok().as_deref())
}

/// The descriptor on which the caller wants announced connections, if any.
pub(super) fn channel(rules: Option<&SandboxOptionalRules>) -> Option<RawFd> {
    Some(rules?.announced_sockets.as_ref()?.channel)
}

/// Drop the rule where another backend decides, and close the caller's channel,
/// so that the caller sees that nobody will use it.
pub(super) fn ignore(rules: &mut Option<SandboxOptionalRules>) {
    if let Some(channel) = channel(rules.as_ref()) {
        // SAFETY: the launcher owns the descriptors that the caller names for it,
        // has checked that this one is open and has no other use, and forgets its
        // number below.
        drop(unsafe { OwnedFd::from_raw_fd(channel) });
    }
    if let Some(rules) = rules {
        rules.local_sockets = None;
        rules.announced_sockets = None;
    }
}

impl LocalSockets {
    /// Returns `None` if the rule is off. `kept` are the descriptors that the
    /// command gets beside its standard streams.
    pub fn prepare(
        rules: Option<&SandboxOptionalRules>,
        kept: &[RawFd],
    ) -> Result<Option<Self>, Rejected> {
        let Some(rules) = rules else {
            return Ok(None);
        };
        if rules.local_sockets.is_none() && rules.delete.as_ref().is_none_or(DeleteRule::is_empty) {
            return Ok(None);
        }
        Self::prepare_rules(rules, kept, service_available())
    }

    pub fn prepare_rules(
        request: &SandboxOptionalRules,
        kept: &[RawFd],
        served: bool,
    ) -> Result<Option<Self>, Rejected> {
        Self::prepare_rules_with(request, kept, served, filter::can_wait_for_deletes)
    }

    fn prepare_rules_with(
        request: &SandboxOptionalRules,
        kept: &[RawFd],
        served: bool,
        can_wait_for_deletes: impl FnOnce() -> bool,
    ) -> Result<Option<Self>, Rejected> {
        let delete = request
            .delete
            .as_ref()
            .filter(|rule| served && !rule.is_empty())
            .filter(|_| can_wait_for_deletes());
        let places = SocketPlaces::resolve(request).map_err(Rejected::rule)?;
        if delete.is_none() && places.is_none() {
            return Ok(None);
        }
        let rules = places
            .map(|places| Self::prepare_sockets(request, kept, served, places))
            .transpose()?;
        let deletes = delete
            .map(|rule: &DeleteRule| {
                handed::check_no_rings(kept).map_err(Rejected::rule)?;
                delete::Deletes::new(rule).map_err(|error| {
                    Rejected::rule(format!("cannot set up delete protection: {error}"))
                })
            })
            .transpose()?;
        Ok(Some(Self {
            rules,
            deletes,
            null: File::options()
                .read(true)
                .write(true)
                .open("/dev/null")
                .map_err(refused)?,
            served,
        }))
    }

    fn prepare_sockets(
        rules: &SandboxOptionalRules,
        kept: &[RawFd],
        served: bool,
        places: SocketPlaces,
    ) -> Result<connect::Rules, Rejected> {
        handed::check_all(kept).map_err(refused)?;
        let channel = channel(Some(rules))
            // SAFETY: as in `ignore`; nothing else reads the number any more.
            .map(|channel| announce::Channel::new(unsafe { OwnedFd::from_raw_fd(channel) }))
            .transpose()
            .map_err(|error| Rejected::rule(format!("announced_sockets.channel: {error}")))?;
        // Without a listed place there is none to which a socket could be moved.
        let (session, moved) = if served && !places.is_empty() {
            (
                SessionSockets::of_user(&places).map_err(refused)?,
                MovedSockets::at_launch(&places).map_err(refused)?,
            )
        } else {
            Default::default()
        };
        Ok(connect::Rules {
            places,
            session,
            moved,
            channel,
            abstract_scoped: false,
        })
    }

    /// Whether a service will answer, or all Unix sockets are closed.
    pub fn served(&self) -> bool {
        self.served
    }

    pub fn serves_deletes(&self) -> bool {
        self.deletes.is_some()
    }

    /// Refuse abstract sockets that the command hasn't made, where the kernel can.
    /// The service will refuse all of them where it can't.
    pub fn scope_abstract(&mut self) -> Result<(), Rejected> {
        if let Some(rules) = &mut self.rules {
            rules.abstract_scoped =
                landlock_backend::scope_abstract_sockets().map_err(landlock_error)?;
        }
        Ok(())
    }

    /// Split the launcher up. Returns only in the process that becomes the
    /// command, or with the error of the process in which it occurred. That
    /// process reports it, and the launcher ends with the same status.
    pub fn start(
        self,
        args: &LaunchArgs,
        hooks: &mut dyn LaunchHooks,
    ) -> Result<InCommand, Rejected> {
        if !self.served {
            return Ok(InCommand::Closed);
        }
        if let Some(deletes) = &self.deletes {
            deletes.check_service().map_err(|error| Rejected::rule(format!(
                "delete protection needs unchanged launcher credentials and a profile that allows reading /proc: {error}"
            )))?;
        }
        // Nobody may read the memory of the launcher and the service or take
        // their descriptors. The command gets this back when it starts.
        // SAFETY: this changes only a flag of this process.
        check(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0 as libc::c_ulong, 0, 0, 0) })
            .map_err(refused)?;
        let signals = CallersSignals::replace().map_err(refused)?;
        let (status, tell_status) = io::pipe().map_err(refused)?;
        match fork().map_err(refused)? {
            Some(service) => {
                // Above all the caller's channel, which only the service may have.
                let deletes = self.deletes.is_some();
                drop((self, tell_status));
                supervise(service, status, args, deletes, hooks)
            }
            None => {
                drop(status);
                self.start_command(signals, tell_status)
            }
        }
    }

    /// Runs in the service.
    fn start_command(
        self,
        signals: CallersSignals,
        status: PipeWriter,
    ) -> Result<InCommand, Rejected> {
        // SAFETY: this changes only a flag of this process.
        check(unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1 as libc::c_ulong, 0, 0, 0) })
            .map_err(refused)?;
        // A signal to the whole group is meant for the command. If it ended the
        // service, the command could not even clean up.
        let mask = block_signals().map_err(refused)?;
        let wakers = Wakers::new().map_err(refused)?;
        let (service, command) = UnixStream::pair().map_err(refused)?;
        match fork().map_err(refused)? {
            Some(process) => {
                drop(command);
                self.serve(process, service.into(), wakers, status.into())
            }
            None => {
                let sockets = self.rules.is_some();
                let announced = self
                    .rules
                    .as_ref()
                    .is_some_and(|rules| rules.channel.is_some());
                let deletes = self.deletes.is_some();
                drop((self, service, wakers, status));
                // SAFETY: both calls change only this process, and `mask` was
                // filled by the kernel.
                unsafe {
                    check(libc::prctl(
                        libc::PR_SET_PDEATHSIG,
                        libc::SIGKILL as libc::c_ulong,
                        0,
                        0,
                        0,
                    ))
                    .map_err(refused)?;
                    drop(signals);
                    check(libc::sigprocmask(
                        libc::SIG_SETMASK,
                        &mask,
                        std::ptr::null_mut(),
                    ))
                    .map_err(refused)?;
                }
                if sockets {
                    process_info::can_be_looked_up(announced).map_err(refused)?;
                }
                Ok(InCommand::Served {
                    service: command.into(),
                    sockets,
                    deletes,
                })
            }
        }
    }

    /// Runs in the service, once the command's process exists. Returns only an
    /// error, and only while the command waits for the service to be ready.
    fn serve(
        self,
        command: libc::pid_t,
        handoff: OwnedFd,
        wakers: Wakers,
        status: OwnedFd,
    ) -> Result<InCommand, Rejected> {
        let Some(listener) = kernel::receive_descriptor(&handoff).map_err(refused)? else {
            // The command's process has failed, and has reported it itself.
            let ended = service::wait_for_end(command).map_err(refused)?;
            service::tell(&status, ended);
            end(0);
        };
        std::env::set_current_dir("/").map_err(refused)?;
        let Self {
            rules,
            deletes,
            null,
            ..
        } = self;
        let mut own: Vec<_> = [&listener, &handoff, &status]
            .into_iter()
            .chain(wakers.descriptors())
            .chain(
                rules
                    .as_ref()
                    .and_then(|rules| rules.channel.as_ref())
                    .map(|channel| channel.descriptor()),
            )
            .map(AsRawFd::as_raw_fd)
            .chain(rules.as_ref().and_then(|rules| rules.moved.descriptor()))
            .collect();
        own.push(null.as_raw_fd());
        fds::close_inherited(None, None, &own, &[]).map_err(refused)?;
        for standard in 0..3 {
            // SAFETY: both numbers are open descriptors of this process.
            check(unsafe { libc::dup2(null.as_raw_fd(), standard) }).map_err(refused)?;
        }
        drop(null);
        let mut handoff = File::from(handoff);
        handoff.write_all(b"R").map_err(refused)?;
        drop(handoff);
        let service = Service::new(listener, rules, deletes, wakers, command, status);
        // Without the service the kernel ends the command's process, and its other
        // programs get no connection any more.
        end(match service.run() {
            Ok(()) => 0,
            Err(_) => crate::SANDBOX_UNAVAILABLE_EXIT_CODE,
        })
    }
}

impl InCommand {
    /// Install the filter. Afterwards this process does nothing but start the
    /// command.
    pub fn install(self) -> Result<(), Rejected> {
        let Self::Served {
            service,
            sockets,
            deletes,
        } = self
        else {
            return filter::install_closed().map_err(refused);
        };
        let listener = if deletes {
            filter::install_with_deletes(sockets)
        } else {
            filter::install_for_service()
        }
        .map_err(refused)?;
        kernel::send_descriptors(
            &service,
            b"L",
            &[listener.as_raw_fd()],
            Duration::from_secs(5),
        )
        .map_err(refused)?;
        // With it the command could answer its own calls.
        drop(listener);
        if File::from(service).read_exact(&mut [0]).is_err() {
            // The service couldn't start, and has reported why.
            end(crate::SANDBOX_UNAVAILABLE_EXIT_CODE);
        }
        Ok(())
    }
}

/// Runs in the launcher, which the caller knows: hold nothing of the caller's, and
/// end as the command does.
fn supervise(
    service: libc::pid_t,
    mut status: PipeReader,
    args: &LaunchArgs,
    deletes: bool,
    hooks: &mut dyn LaunchHooks,
) -> ! {
    close_kept(&args.keep_fds);
    // The caller must see its end when the command starts, not when it ends.
    close_kept(args.channel_fd().as_slice());
    let mut bytes = [0; size_of::<libc::c_int>()];
    let status = match status.read_exact(&mut bytes) {
        Ok(()) => {
            if deletes {
                report_refusals(status, hooks);
            }
            libc::c_int::from_ne_bytes(bytes)
        }
        // The service has ended first: it has failed, or the command ended it.
        Err(_) => {
            service::wait_for_end(service).unwrap_or(crate::SANDBOX_UNAVAILABLE_EXIT_CODE << 8)
        }
    };
    exit_with_status(ExitStatus::from_raw(status))
}

fn report_refusals(mut status: PipeReader, hooks: &mut dyn LaunchHooks) {
    let mut count = [0; size_of::<u64>()];
    if status.read_exact(&mut count).is_err() {
        return;
    }
    let count = u64::from_ne_bytes(count);
    if count == 0 {
        return;
    }
    let mut path = Vec::new();
    if status.read_to_end(&mut path).is_ok() {
        let path = PathBuf::from(std::ffi::OsString::from_vec(path));
        hooks.report(&LaunchEvent::DeleteRefusals {
            count,
            first: &path,
        });
    }
}

/// End this process without running anything that the launcher's own program has
/// registered for its end: that is for the process that the caller knows.
fn end(code: i32) -> ! {
    // SAFETY: the call has no preconditions.
    unsafe { libc::_exit(code) }
}

/// `None` in the new process, its number in the old one.
fn fork() -> io::Result<Option<libc::pid_t>> {
    // SAFETY: the launcher has a single thread, so the new process has all of it
    // and no lock is held.
    let process = check(unsafe { libc::fork() })?;
    Ok((process != 0).then_some(process))
}

/// The terminal's signals reach the whole group, and the launcher must outlive
/// the command to pass its status on. The caller can also have ignored `SIGCHLD`,
/// and then the kernel would throw the status away. Dropping this puts the
/// caller's choices back, for the command.
struct CallersSignals {
    _replaced: [ReplacedSignal; 3],
}

impl CallersSignals {
    fn replace() -> io::Result<Self> {
        Ok(Self {
            _replaced: [
                ReplacedSignal::new(libc::SIGINT, libc::SIG_IGN)?,
                ReplacedSignal::new(libc::SIGQUIT, libc::SIG_IGN)?,
                ReplacedSignal::new(libc::SIGCHLD, libc::SIG_DFL)?,
            ],
        })
    }
}

/// Block every signal that can be blocked, and return the mask from before.
fn block_signals() -> io::Result<libc::sigset_t> {
    // SAFETY: `sigfillset` initializes the new mask, and the kernel the old one.
    unsafe {
        let (mut all, mut before) = (std::mem::zeroed(), std::mem::zeroed());
        libc::sigfillset(&mut all);
        check(libc::sigprocmask(libc::SIG_SETMASK, &all, &mut before))?;
        Ok(before)
    }
}

#[cfg(test)]
#[test]
fn only_the_two_strictest_yama_settings_leave_the_command_without_a_service() {
    for scope in ["2", "3", "2\n", "3\n"] {
        assert!(!service_can_look(Some(scope)), "{scope:?}");
    }
    for scope in [None, Some("0\n"), Some("1\n"), Some("")] {
        assert!(service_can_look(scope), "{scope:?}");
    }
}

#[cfg(test)]
#[test]
fn delete_protection_leaves_the_target_running_when_ptrace_is_unavailable() {
    let rules = SandboxOptionalRules {
        delete: Some(DeleteRule {
            within: vec!["/fixture".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(LocalSockets::prepare_rules(&rules, &[], false)
        .unwrap()
        .is_none());
}

#[cfg(test)]
#[test]
fn delete_protection_is_unavailable_without_killable_waits() {
    let old_kernel = || {
        filter::probe_delete_wait(|flags| {
            assert_eq!(
                flags,
                libc::SECCOMP_FILTER_FLAG_NEW_LISTENER
                    | libc::SECCOMP_FILTER_FLAG_WAIT_KILLABLE_RECV
            );
            Some(libc::EINVAL)
        })
    };
    let mut rules = SandboxOptionalRules {
        delete: Some(DeleteRule {
            within: vec!["/fixture".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(
        LocalSockets::prepare_rules_with(&rules, &[], true, old_kernel)
            .unwrap()
            .is_none()
    );
    rules.local_sockets = Some(Vec::new());
    let sockets = LocalSockets::prepare_rules_with(&rules, &[], true, old_kernel)
        .unwrap()
        .unwrap();
    assert!(sockets.served());
    assert!(!sockets.serves_deletes());
}
