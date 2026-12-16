use super::super::fds;
use crate::{FailureReason, NetworkPolicy, SANDBOX_UNAVAILABLE_EXIT_CODE};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{self, Command, ExitStatus};

pub(super) const COMPLETE: &[u8; 1] = b"C";

pub(super) struct Handoff {
    reader: File,
    writer: File,
    sigint: IgnoredSignal,
    sigquit: IgnoredSignal,
}

impl Handoff {
    pub(super) fn new() -> io::Result<Self> {
        let mut fds = [-1; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            reader: unsafe { File::from_raw_fd(fds[0]) },
            writer: unsafe { File::from_raw_fd(fds[1]) },
            // Both the supervisor and bwrap's monitor are in the terminal's
            // foreground group. Install the ignores before spawn so the
            // monitor inherits them and waits for the payload's real status.
            sigint: IgnoredSignal::new(libc::SIGINT)?,
            sigquit: IgnoredSignal::new(libc::SIGQUIT)?,
        })
    }

    pub(super) fn payload_signals(&self) -> PayloadSignals {
        PayloadSignals {
            ignore_int: self.sigint.previous.sa_sigaction == libc::SIG_IGN,
            ignore_quit: self.sigquit.previous.sa_sigaction == libc::SIG_IGN,
        }
    }

    pub(super) fn writer_fd(&self) -> RawFd {
        self.writer.as_raw_fd()
    }

    pub(super) fn supervise(
        self,
        command: &mut Command,
        failure_fd: Option<RawFd>,
        network: NetworkPolicy,
        keep_fds: &[RawFd],
    ) -> Result<(), FailureReason> {
        let Self { reader, writer, .. } = self;
        let fd = writer.as_raw_fd();
        let payload_fds = keep_fds.to_vec();
        // Keep the fresh pipe's own descriptor number. A fixed slot could
        // replace a descriptor the caller asked to pass through unchanged.
        unsafe {
            command.pre_exec(move || {
                fds::set_cloexec(fd, false)?;
                fds::inherit_on_exec(&payload_fds)
            });
        }
        // Inherit stdio, the process group and the controlling terminal. The
        // caller's process-group signals still reach the payload.
        let mut child = command.spawn().map_err(|error| {
            if network == NetworkPolicy::Off {
                FailureReason::NetworkOffUnenforceable
            } else if error.kind() == io::ErrorKind::NotFound {
                FailureReason::BubblewrapMissing
            } else {
                FailureReason::RuleRejected
            }
        })?;
        drop(writer);
        // The supervisor must not keep an extra copy after bwrap takes over.
        for &fd in keep_fds {
            unsafe { libc::close(fd) };
        }
        // Bubblewrap closes extra descriptors in its monitor. The inner
        // launcher then holds the writer until exec (or until it reports an
        // error). Read before waiting: a successful target can be long-lived.
        let mut bytes = Vec::new();
        let read = reader.take(128).read_to_end(&mut bytes);
        if read.is_ok() && bytes == COMPLETE {
            if let Some(fd) = failure_fd {
                // The caller must receive EOF before the target exits.
                unsafe { libc::close(fd) };
            }
            let status = child
                .wait()
                .unwrap_or_else(|_| process::exit(SANDBOX_UNAVAILABLE_EXIT_CODE));
            exit_with_status(status);
        }
        let _ = child.wait();
        let early_failure = if network == NetworkPolicy::Off {
            // Bubblewrap did not reach the inner launcher. It may have failed
            // to create the requested network namespace after the preflight.
            FailureReason::NetworkOffUnenforceable
        } else {
            FailureReason::RuleRejected
        };
        Err(decode_setup_failure(&bytes).unwrap_or(early_failure))
    }
}

fn decode_setup_failure(bytes: &[u8]) -> Option<FailureReason> {
    let detail = bytes.strip_prefix(COMPLETE).unwrap_or(bytes);
    [
        FailureReason::LandlockUnavailable,
        FailureReason::ProfileInvalid,
        FailureReason::ProfileVersionMismatch,
        FailureReason::RuleRejected,
        FailureReason::DenyCheckFailed,
        FailureReason::TargetExecFailed,
    ]
    .into_iter()
    .find(|reason| detail.strip_suffix(b"\n") == Some(reason.code().as_bytes()))
}

#[cfg(test)]
#[test]
fn inner_exec_failure_keeps_its_reason_after_setup_ack() {
    assert_eq!(
        decode_setup_failure(b"Ctarget_exec_failed\n"),
        Some(FailureReason::TargetExecFailed)
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    #[test]
    #[ignore]
    fn handoff_child() {
        if std::env::var_os("CK_HANDOFF_CHILD").is_none() {
            return;
        }
        fds::set_cloexec(4, true).unwrap();
        let handoff = Handoff::new().unwrap();
        let mut inner = Command::new("/bin/bash");
        inner.args([
            "-c",
            "printf C >&\"$1\" && printf payload >&4",
            "handoff",
            &handoff.writer_fd().to_string(),
        ]);
        handoff
            .supervise(&mut inner, None, NetworkPolicy::Off, &[4])
            .unwrap();
    }

    #[test]
    fn bubblewrap_handoff_kept_fds_do_not_collide_with_setup_pipe() {
        let (mut reader, writer) = UnixStream::pair().unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut supervisor = Command::new(std::env::current_exe().unwrap());
        supervisor
            .args([
                "--exact",
                "launch::bubblewrap::handoff::tests::handoff_child",
                "--ignored",
            ])
            .env("CK_HANDOFF_CHILD", "1");
        let fd = writer.as_raw_fd();
        unsafe {
            supervisor.pre_exec(move || {
                if libc::dup2(fd, 4) < 0 {
                    return Err(io::Error::last_os_error());
                }
                fds::set_cloexec(4, false)
            });
        }
        let output = supervisor.output().unwrap();
        drop(writer);
        assert!(output.status.success(), "{output:?}");
        let mut message = String::new();
        reader.read_to_string(&mut message).unwrap();
        assert_eq!(message, "payload");
    }
}

#[derive(Deserialize, Serialize)]
pub(super) struct PayloadSignals {
    pub(super) ignore_int: bool,
    pub(super) ignore_quit: bool,
}

impl PayloadSignals {
    pub(super) fn restore(&self) -> io::Result<()> {
        // Only SIG_IGN survives exec; a caught signal becomes SIG_DFL.
        for (signal, ignored) in [
            (libc::SIGINT, self.ignore_int),
            (libc::SIGQUIT, self.ignore_quit),
        ] {
            let disposition = if ignored {
                libc::SIG_IGN
            } else {
                libc::SIG_DFL
            };
            replace_disposition(signal, disposition)?;
        }
        Ok(())
    }
}

struct IgnoredSignal {
    signal: libc::c_int,
    previous: libc::sigaction,
}

impl IgnoredSignal {
    fn new(signal: libc::c_int) -> io::Result<Self> {
        Ok(Self {
            signal,
            previous: replace_disposition(signal, libc::SIG_IGN)?,
        })
    }
}

impl Drop for IgnoredSignal {
    fn drop(&mut self) {
        // If setup fails and supervision returns, restore the caller's action.
        unsafe { libc::sigaction(self.signal, &self.previous, std::ptr::null_mut()) };
    }
}

fn replace_disposition(
    signal: libc::c_int,
    disposition: libc::sighandler_t,
) -> io::Result<libc::sigaction> {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        let mut previous = std::mem::zeroed();
        action.sa_sigaction = disposition;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(signal, &action, &mut previous) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(previous)
    }
}

fn exit_with_status(status: ExitStatus) -> ! {
    if let Some(signal) = status.signal() {
        // Do not send a second signal to the group. Reproduce the child's
        // signal status on the supervisor only, even if it inherited a mask.
        unsafe {
            let mut set = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, signal);
            libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        process::exit(128 + signal);
    }
    process::exit(status.code().unwrap_or(255))
}
