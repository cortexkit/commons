use super::super::{fds, Fault, LaunchFailure, Rejected};
use crate::{FailureReason, InnerFailure, LaunchHooks, NetworkPolicy, ReasonDelivery};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{self, Child, Command, ExitStatus};

pub(super) const COMPLETE: &[u8; 1] = b"C";
pub(super) const FAILED: &[u8; 1] = b"F";

pub(super) struct Handoff {
    reader: File,
    writer: File,
    sigint: ReplacedSignal,
    sigquit: ReplacedSignal,
}

/// bubblewrap ended before the re-entered launcher acknowledged its setup.
pub(super) struct SetupFailure {
    failure: InnerFailure,
    /// The setup pipe was closed by all its holders without a single byte. The
    /// re-entered launcher holds this pipe until it starts the target, and
    /// writes to it before that. So the target has not run and can't run later.
    pub(super) silent: bool,
}

impl SetupFailure {
    pub(super) fn exit_code(&self) -> Option<i32> {
        self.failure.status.code()
    }

    pub(super) fn report(&self, hooks: &mut dyn LaunchHooks) -> LaunchFailure {
        LaunchFailure {
            reason: self.failure.reason,
            exit_code: hooks.on_inner_failure(&self.failure),
        }
    }
}

/// The supervisor must not keep extra copies of the target's descriptors: whoever
/// waits for the end of a pipe would wait for the supervisor too.
pub(in crate::launch) fn close_kept(keep_fds: &[RawFd]) {
    for &fd in keep_fds {
        // SAFETY: the launcher owns the kept descriptors and is done with them.
        unsafe { libc::close(fd) };
    }
}

impl Handoff {
    pub(super) fn new() -> io::Result<Self> {
        let mut fds = [-1; 2];
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: pipe2 returned two newly owned descriptors.
        let (reader, writer) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
        // SAFETY: this changes only the status flags of the live read end;
        // the independently opened write end remains blocking.
        if unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            reader,
            writer,
            // Both the supervisor and bwrap's monitor are in the terminal's
            // foreground group. Install the ignores before spawn so the
            // monitor inherits them and waits for the payload's real status.
            sigint: ReplacedSignal::new(libc::SIGINT, libc::SIG_IGN)?,
            sigquit: ReplacedSignal::new(libc::SIGQUIT, libc::SIG_IGN)?,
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

    /// Run bubblewrap. If the target starts, exit with its status and never
    /// return. Otherwise the kept descriptors are still open on return, so that
    /// the caller can start bubblewrap once more.
    pub(super) fn supervise(
        self,
        command: &mut Command,
        failure_fd: Option<RawFd>,
        network: NetworkPolicy,
        keep_fds: &[RawFd],
        reasons: ReasonDelivery,
    ) -> Result<SetupFailure, Fault> {
        let Self {
            mut reader, writer, ..
        } = self;
        let fd = writer.as_raw_fd();
        let payload_fds = keep_fds.to_vec();
        // Keep the fresh pipe's own descriptor number. A fixed slot could
        // replace a descriptor the caller asked to pass through unchanged.
        // SAFETY: the writer and kept descriptors are live at spawn, and
        // the child changes their flags using only async-signal-safe fcntl.
        unsafe {
            command.pre_exec(move || {
                fds::set_cloexec(fd, false)?;
                fds::inherit_on_exec(&payload_fds)
            });
        }
        // Inherit stdio, the process group and the controlling terminal. The
        // caller's process-group signals still reach the payload.
        let mut child = command.spawn().map_err(|error| {
            let reason = if network == NetworkPolicy::Off {
                FailureReason::NetworkOffUnenforceable
            } else if error.kind() == io::ErrorKind::NotFound {
                FailureReason::BubblewrapMissing
            } else {
                FailureReason::RuleRejected
            };
            Rejected::new(
                reason,
                format!(
                    "cannot execute {}: {error}",
                    command.get_program().to_string_lossy()
                ),
            )
        })?;
        drop(writer);
        let early_reason = if network == NetworkPolicy::Off {
            // Namespace setup can fail even after the initial probe succeeded.
            FailureReason::NetworkOffUnenforceable
        } else {
            FailureReason::RuleRejected
        };
        let Watched {
            bytes,
            exited,
            closed,
        } = watch_setup(&mut reader, &mut child, early_reason)?;
        drop(reader);
        if bytes == COMPLETE {
            close_kept(keep_fds);
            if let Some(fd) = failure_fd {
                // The caller must receive EOF before the target exits.
                unsafe { libc::close(fd) };
            }
            let status = exited.map_or_else(|| child.wait(), Ok).map_err(|error| {
                Fault::AfterPipeClosed(Rejected::rule(format!(
                    "cannot wait for bubblewrap: {error}"
                )))
            })?;
            exit_with_status(status);
        }
        let status = exited.map_or_else(|| child.wait(), Ok).map_err(|error| {
            Rejected::new(early_reason, format!("cannot wait for bubblewrap: {error}"))
        })?;
        let code = (reasons == ReasonDelivery::FailureFd)
            .then(|| decode_setup_failure(&bytes))
            .flatten();
        let failure = InnerFailure {
            reason: code.unwrap_or(early_reason),
            status,
            reported: match reasons {
                ReasonDelivery::FailureFd => code.is_some(),
                ReasonDelivery::Caller => bytes == FAILED,
            },
        };
        Ok(SetupFailure {
            failure,
            silent: closed && bytes.is_empty(),
        })
    }
}

struct Watched {
    bytes: Vec<u8>,
    exited: Option<ExitStatus>,
    /// Reading reached the end, so no process can write to the pipe any more.
    closed: bool,
}

fn watch_setup(
    reader: &mut File,
    child: &mut Child,
    early_reason: FailureReason,
) -> Result<Watched, Rejected> {
    let read = |reader: &mut File, bytes: &mut Vec<u8>| {
        drain_setup(reader, bytes).map_err(|error| {
            Rejected::new(
                early_reason,
                format!("cannot read bubblewrap setup descriptor: {error}"),
            )
        })
    };
    let mut bytes = Vec::new();
    loop {
        if read(reader, &mut bytes)? {
            // EOF can arrive as soon as the target execs. Do not wait for a
            // long-lived target before closing the supervisor's failure pipe.
            return Ok(Watched {
                bytes,
                exited: None,
                closed: true,
            });
        }
        if let Some(status) = child.try_wait().map_err(|error| {
            Rejected::new(early_reason, format!("cannot wait for bubblewrap: {error}"))
        })? {
            // A surviving writer can keep the descriptor open, but the child
            // cannot write anything else. Drain what is ready without waiting.
            let closed = read(reader, &mut bytes)?;
            return Ok(Watched {
                bytes,
                exited: Some(status),
                closed,
            });
        }
        let mut fd = libc::pollfd {
            fd: reader.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: fd is an initialized pollfd for the live setup pipe. A
        // finite timeout lets the loop notice child exit even without pipe EOF.
        if unsafe { libc::poll(&mut fd, 1, 25) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(Rejected::new(
                    early_reason,
                    format!("cannot poll bubblewrap setup descriptor: {error}"),
                ));
            }
        }
    }
}

fn drain_setup(reader: &mut File, bytes: &mut Vec<u8>) -> io::Result<bool> {
    let mut buffer = [0; 128];
    while bytes.len() < buffer.len() {
        let remaining = buffer.len() - bytes.len();
        match reader.read(&mut buffer[..remaining]) {
            Ok(0) => return Ok(true),
            Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    // A valid setup message is shorter than the cap. Stop reading and let the
    // caller close the read end instead of waiting for an overlong message.
    Ok(true)
}

fn decode_setup_failure(bytes: &[u8]) -> Option<FailureReason> {
    let reason_bytes = bytes.strip_prefix(COMPLETE).unwrap_or(bytes);
    [
        FailureReason::LandlockUnavailable,
        FailureReason::ProfileInvalid,
        FailureReason::ProfileVersionMismatch,
        FailureReason::RuleRejected,
        FailureReason::DenyCheckFailed,
        FailureReason::TargetExecFailed,
    ]
    .into_iter()
    .find(|reason| reason_bytes.strip_suffix(b"\n") == Some(reason.code().as_bytes()))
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
    use crate::launch::hooks::DefaultHooks;
    use std::os::unix::net::UnixStream;
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore]
    fn handoff_child() {
        let Some(mode) = std::env::var_os("CK_HANDOFF_CHILD") else {
            return;
        };
        if mode == "refuse" {
            let handoff = Handoff::new().unwrap();
            let mut child = Command::new("/bin/bash");
            child.args([
                "-c",
                "printf 'Ctarget_exec_failed\\n' >&\"$1\"; exit 43",
                "handoff",
                &handoff.writer_fd().to_string(),
            ]);
            let failure = handoff
                .supervise(
                    &mut child,
                    None,
                    NetworkPolicy::Inherit,
                    &[],
                    ReasonDelivery::FailureFd,
                )
                .unwrap()
                .report(&mut DefaultHooks);
            assert_eq!(failure.reason, FailureReason::TargetExecFailed);
            assert_eq!(failure.exit_code, ExitCode::from(43));
            return;
        }
        if mode == "caller" {
            struct Hooks(bool);
            impl LaunchHooks for Hooks {
                fn on_inner_failure(&mut self, failure: &InnerFailure) -> ExitCode {
                    assert_eq!(failure.status.code(), Some(43));
                    assert_eq!(failure.reason, FailureReason::RuleRejected);
                    assert_eq!(failure.reported, self.0);
                    ExitCode::from(52)
                }
            }
            for (script, reported) in [("printf F >&\"$1\"; exit 43", true), ("exit 43", false)] {
                let handoff = Handoff::new().unwrap();
                let mut child = Command::new("/bin/bash");
                child.args(["-c", script, "handoff", &handoff.writer_fd().to_string()]);
                let failure = handoff
                    .supervise(
                        &mut child,
                        None,
                        NetworkPolicy::Inherit,
                        &[],
                        ReasonDelivery::Caller,
                    )
                    .unwrap()
                    .report(&mut Hooks(reported));
                assert_eq!(failure.exit_code, ExitCode::from(52));
            }
            return;
        }
        if mode == "signal" || mode == "linger" {
            let handoff = Handoff::new().unwrap();
            let mut child = Command::new("/bin/bash");
            let script = if mode == "signal" {
                "kill -TERM \"$$\""
            } else {
                r#"
                ( : >"$2/holding"; while [ -d "$2" ] && [ ! -e "$2/release" ]; do sleep 0.02; done ) </dev/null >/dev/null 2>&1 &
                while [ ! -e "$2/holding" ]; do sleep 0.02; done
                printf 'deny_check_failed\n' >&"$1"
                exit 43
                "#
            };
            child.args(["-c", script, "handoff", &handoff.writer_fd().to_string()]);
            if let Some(directory) = std::env::var_os("CK_HANDOFF_LINGER_DIR") {
                child.arg(directory);
            }
            struct Hooks {
                signaled: bool,
                called: bool,
            }
            impl LaunchHooks for Hooks {
                fn on_inner_failure(&mut self, failure: &InnerFailure) -> ExitCode {
                    self.called = true;
                    if self.signaled {
                        assert_eq!(failure.status.signal(), Some(libc::SIGTERM));
                        assert_eq!(failure.reason, FailureReason::RuleRejected);
                        assert!(!failure.reported);
                    } else {
                        assert_eq!(failure.status.code(), Some(43));
                        assert_eq!(failure.reason, FailureReason::DenyCheckFailed);
                        assert!(failure.reported);
                    }
                    ExitCode::from(52)
                }
            }
            let mut hooks = Hooks {
                signaled: mode == "signal",
                called: false,
            };
            let failure = handoff
                .supervise(
                    &mut child,
                    None,
                    NetworkPolicy::Inherit,
                    &[],
                    ReasonDelivery::FailureFd,
                )
                .unwrap()
                .report(&mut hooks);
            assert!(hooks.called);
            assert_eq!(failure.exit_code, ExitCode::from(52));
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
            .supervise(
                &mut inner,
                None,
                NetworkPolicy::Off,
                &[4],
                ReasonDelivery::FailureFd,
            )
            .unwrap();
    }

    fn supervisor(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "launch::bubblewrap::handoff::tests::handoff_child",
                "--ignored",
            ])
            .env("CK_HANDOFF_CHILD", mode);
        command
    }

    #[test]
    fn bubblewrap_handoff_forwards_inner_selected_exit_code() {
        let output = supervisor("refuse").output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    #[test]
    fn bubblewrap_handoff_classifies_caller_refusal_without_a_reason_code() {
        let output = supervisor("caller").output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    #[test]
    fn bubblewrap_handoff_reports_signal_before_acknowledgement() {
        let output = supervisor("signal").output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    #[test]
    fn bubblewrap_handoff_finishes_with_a_lingering_setup_writer() {
        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path();
        let mut child = supervisor("linger")
            .env("CK_HANDOFF_LINGER_DIR", directory)
            .stdout(process::Stdio::piped())
            .stderr(process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let exited = loop {
            if child.try_wait().unwrap().is_some() {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // Release the writer even if the supervisor did not finish in time.
        std::fs::write(directory.join("release"), b"").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(directory.join("holding").exists(), "{output:?}");
        assert!(exited, "supervisor waited for a surviving setup writer");
        assert!(output.status.success(), "{output:?}");
    }

    #[test]
    fn bubblewrap_handoff_kept_fds_do_not_collide_with_setup_pipe() {
        let (mut reader, writer) = UnixStream::pair().unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut supervisor = supervisor("1");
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

/// Another action for a signal, until this value is dropped.
pub(in crate::launch) struct ReplacedSignal {
    signal: libc::c_int,
    previous: libc::sigaction,
}

impl ReplacedSignal {
    pub(in crate::launch) fn new(
        signal: libc::c_int,
        disposition: libc::sighandler_t,
    ) -> io::Result<Self> {
        Ok(Self {
            signal,
            previous: replace_disposition(signal, disposition)?,
        })
    }
}

impl Drop for ReplacedSignal {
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

pub(in crate::launch) fn exit_with_status(status: ExitStatus) -> ! {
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
