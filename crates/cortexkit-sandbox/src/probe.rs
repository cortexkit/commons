use crate::{Availability, FailureReason, NetworkPolicy, ReadPolicy, SandboxProfile};
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Launch the supplied `ck-sandbox-launch`-compatible binary with minimal
/// profiles to check both network settings. The results are not cached.
///
/// On Linux, an available result for network-on may come from Landlock,
/// while network-off requires working bubblewrap with a private network
/// namespace. A successful probe does not validate any caller-supplied profile.
pub fn probe(launcher: &Path) -> Availability {
    let Ok(directory) = tempfile::tempdir() else {
        return Availability {
            network_on: Err(FailureReason::RuleRejected),
            network_off: Err(FailureReason::RuleRejected),
        };
    };
    let root = directory.path();
    let network_on = check(launcher, root, NetworkPolicy::Inherit, false);
    #[cfg(target_os = "linux")]
    let network_on = if network_on == Err(FailureReason::LandlockUnavailable) {
        check(launcher, root, NetworkPolicy::Inherit, true)
    } else {
        network_on
    };
    let network_off = check(
        launcher,
        root,
        NetworkPolicy::Off,
        cfg!(target_os = "linux"),
    );
    Availability {
        network_on,
        network_off,
    }
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

fn check(
    launcher: &Path,
    root: &Path,
    network: NetworkPolicy,
    mounts: bool,
) -> Result<(), FailureReason> {
    let rejected = |_| FailureReason::RuleRejected;
    let mut profile = SandboxProfile::build(
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        root.to_path_buf(),
    )
    .map_err(|_| FailureReason::RuleRejected)?;
    profile.reads = ReadPolicy::DenyList;
    profile.network = network;
    if mounts {
        profile.linux_mounts = Some(Default::default());
        profile.die_with_parent = true;
    }

    // Regular files cannot block the probe waiting for a descendant to close
    // a pipe. These anonymous files live in the private probe directory.
    let mut input = tempfile::tempfile_in(root).map_err(rejected)?;
    let mut failure = tempfile::tempfile_in(root).map_err(rejected)?;
    let mut output = tempfile::tempfile_in(root).map_err(rejected)?;
    let bytes = serde_json::to_vec(&profile).map_err(|_| FailureReason::RuleRejected)?;
    input.write_all(&bytes).map_err(rejected)?;
    input.rewind().map_err(rejected)?;
    let profile_fd = input.as_raw_fd();
    let failure_fd = failure.as_raw_fd();
    let mut command = Command::new(launcher);
    command
        .arg("--profile-fd")
        .arg(profile_fd.to_string())
        .arg("--failure-fd")
        .arg(failure_fd.to_string())
        .args(["--", "/bin/echo", "ck-sandbox-probe"])
        .stdin(Stdio::null())
        .stdout(output.try_clone().map_err(rejected)?)
        .stderr(Stdio::null())
        .process_group(0);
    // SAFETY: the files stay open through spawn; only descriptor flags in
    // the forked child are changed by the async-signal-safe fcntl calls.
    unsafe {
        command.pre_exec(move || {
            for fd in [profile_fd, failure_fd] {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(rejected)?;
    let status = wait_for_probe(&mut child, PROBE_TIMEOUT).map_err(rejected)?;
    failure.rewind().map_err(rejected)?;
    let mut bytes = Vec::new();
    failure
        .take(128)
        .read_to_end(&mut bytes)
        .map_err(rejected)?;
    if status.success() && bytes.is_empty() {
        output.rewind().map_err(rejected)?;
        output.take(32).read_to_end(&mut bytes).map_err(rejected)?;
        if bytes == b"ck-sandbox-probe\n" {
            return Ok(());
        }
        return Err(FailureReason::RuleRejected);
    }
    Err(decode_failure(&bytes))
}

fn wait_for_probe(child: &mut Child, timeout: Duration) -> io::Result<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            // The unreaped child leads a group created only for this probe.
            unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = child.wait();
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

fn decode_failure(bytes: &[u8]) -> FailureReason {
    [
        FailureReason::BubblewrapMissing,
        FailureReason::BubblewrapTooOld,
        FailureReason::UserNamespacesBlocked,
        FailureReason::LandlockUnavailable,
        FailureReason::ProfileInvalid,
        FailureReason::ProfileVersionMismatch,
        FailureReason::DenyCheckFailed,
        FailureReason::TargetExecFailed,
        FailureReason::NetworkOffUnenforceable,
    ]
    .into_iter()
    .find(|reason| bytes.strip_suffix(b"\n") == Some(reason.code().as_bytes()))
    .unwrap_or(FailureReason::RuleRejected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_probe_timeout_kills_and_reaps_its_launcher() {
        let mut child = Command::new("/bin/sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap();
        let error = wait_for_probe(&mut child, Duration::ZERO).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(child.try_wait().unwrap().is_some());
    }
}
