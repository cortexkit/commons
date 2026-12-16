use crate::{FailureReason, SandboxProfile, SANDBOX_PROFILE_VERSION};
#[cfg(target_os = "linux")]
use crate::{NetworkPolicy, ReadPolicy};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "linux")]
mod bubblewrap;
mod fds;
#[cfg(target_os = "linux")]
pub mod landlock_backend;
#[cfg(test)]
mod parity;
#[cfg(any(target_os = "macos", test))]
mod seatbelt;

/// Apply a profile and replace this process with the target. Bubblewrap runs
/// the same executable again, inserting `reentry_prefix` before its options.
/// If `allow_profile_file` is true, the caller may use a private file instead
/// of a descriptor; the file is removed after reading it.
/// Repeat `--keep-fd N` to pass open descriptors to the target unchanged.
///
/// A pre-exec failure is written to the supplied failure pipe where possible.
/// The entry point must exit with status 78 on `Err`; never retry in this process.
///
/// # Safety
/// Use only in a dedicated, single-threaded launcher. The process must own all
/// inherited descriptors, and no Rust object may still own one of the raw
/// descriptors passed in the arguments or closed by the sweep. The arguments
/// (including reserved internal flags) must come from the trusted caller.
pub unsafe fn run_launcher(
    args: impl IntoIterator<Item = OsString>,
    reentry_prefix: &[OsString],
    allow_profile_file: bool,
) -> Result<(), FailureReason> {
    let (args, valid) = LaunchArgs::parse(args, allow_profile_file);
    let result = if valid {
        launch(&args, reentry_prefix)
    } else {
        Err(FailureReason::ProfileInvalid)
    };
    if let Err(reason) = result {
        if let Some(fd) = args.failure_fd {
            let _ = write_reason(fd, reason);
        }
    }
    result
}

fn launch(args: &LaunchArgs, reentry_prefix: &[OsString]) -> Result<(), FailureReason> {
    for &fd in &args.keep_fds {
        fds::set_cloexec(fd, true).map_err(|_| FailureReason::ProfileInvalid)?;
    }
    if let Some(fd) = args.failure_fd {
        fds::set_cloexec(fd, true).map_err(|_| FailureReason::ProfileInvalid)?;
    }
    fds::close_inherited(args.profile_fd, args.failure_fd, &args.keep_fds)
        .map_err(|_| FailureReason::RuleRejected)?;

    #[cfg(target_os = "linux")]
    if args.bwrap_inner {
        bubblewrap::apply_inner(args)?;
        return exec_target(args, args.target_command());
    }

    let bytes = if let Some(fd) = args.profile_fd {
        read_profile_fd(fd)
    } else {
        read_profile_file(
            args.profile_file
                .as_deref()
                .ok_or(FailureReason::ProfileInvalid)?,
        )
    }?;
    let profile = decode_profile(&bytes)?;
    let profile = profile
        .canonicalize_for_launch()
        .map_err(|_| FailureReason::ProfileInvalid)?;

    #[cfg(target_os = "linux")]
    if profile.linux_mounts.is_some() {
        return bubblewrap::launch(args, profile, reentry_prefix);
    }

    let _ = reentry_prefix;
    #[cfg(target_os = "macos")]
    let command = {
        let (command, exec_reads) = if profile.enforce_macos_read_allow_list {
            seatbelt::prepare_target(&args.command)?
        } else {
            (args.target_command(), Vec::new())
        };
        seatbelt::apply(&profile, &exec_reads).map_err(|_| FailureReason::RuleRejected)?;
        verify_denies(&profile.must_be_denied_after_apply)?;
        command
    };
    #[cfg(target_os = "linux")]
    let command = {
        if profile.network == NetworkPolicy::Off {
            return Err(FailureReason::NetworkOffUnenforceable);
        }
        apply_linux_sandbox(&profile, &[])?;
        args.target_command()
    };
    exec_target(args, command)
}

#[derive(Debug, Default)]
struct LaunchArgs {
    #[cfg(target_os = "linux")]
    bwrap_inner: bool,
    profile_fd: Option<RawFd>,
    profile_file: Option<PathBuf>,
    failure_fd: Option<RawFd>,
    keep_fds: Vec<RawFd>,
    command: Vec<OsString>,
}

impl LaunchArgs {
    fn parse(args: impl IntoIterator<Item = OsString>, allow_profile_file: bool) -> (Self, bool) {
        let mut parsed = Self::default();
        let mut args = args.into_iter().peekable();
        let mut valid = true;
        while let Some(arg) = args.next() {
            if arg == "--" {
                parsed.command.extend(args);
                break;
            }
            let (flag, inline) = arg
                .to_str()
                .and_then(|arg| arg.split_once('='))
                .map_or_else(
                    || (arg.to_str().unwrap_or(""), None),
                    |(flag, value)| (flag, Some(OsString::from(value))),
                );
            let value = || {
                inline.or_else(|| {
                    // Leave a following option available for failure-pipe reporting.
                    if args
                        .peek()
                        .is_some_and(|arg| arg.as_encoded_bytes().starts_with(b"--"))
                    {
                        return None;
                    }
                    args.next()
                })
            };
            match flag {
                "--profile-fd" if parsed.profile_fd.is_none() => {
                    parsed.profile_fd = parse_fd(value());
                    valid &= parsed.profile_fd.is_some();
                }
                "--failure-fd" if parsed.failure_fd.is_none() => {
                    parsed.failure_fd = parse_fd(value());
                    valid &= parsed.failure_fd.is_some();
                }
                "--keep-fd" => match parse_fd(value()) {
                    Some(fd) => parsed.keep_fds.push(fd),
                    None => valid = false,
                },
                "--profile-file" if allow_profile_file && parsed.profile_file.is_none() => {
                    parsed.profile_file = value().map(PathBuf::from);
                    valid &= parsed.profile_file.is_some();
                }
                #[cfg(target_os = "linux")]
                "--bwrap-inner" if !parsed.bwrap_inner && arg == "--bwrap-inner" => {
                    parsed.bwrap_inner = true;
                }
                _ => valid = false,
            }
        }
        if parsed.profile_fd.is_some() && parsed.profile_fd == parsed.failure_fd {
            // Do not write to the profile input if it was also named as output.
            parsed.failure_fd = None;
            valid = false;
        }
        parsed.keep_fds.sort_unstable();
        valid &= !parsed.keep_fds.windows(2).any(|pair| pair[0] == pair[1]);
        valid &= parsed
            .keep_fds
            .iter()
            .all(|&fd| Some(fd) != parsed.profile_fd && Some(fd) != parsed.failure_fd);
        valid &= parsed.profile_fd.is_some() ^ parsed.profile_file.is_some();
        valid &= parsed
            .command
            .first()
            .is_some_and(|command| !command.is_empty());
        (parsed, valid)
    }

    fn target_command(&self) -> Command {
        let mut command = Command::new(&self.command[0]);
        command.args(&self.command[1..]);
        command
    }
}

fn parse_fd(value: Option<OsString>) -> Option<RawFd> {
    value
        .and_then(|value| value.to_str()?.parse::<RawFd>().ok())
        .filter(|&fd| fd >= 3)
}

fn read_profile_fd(fd: RawFd) -> Result<Vec<u8>, FailureReason> {
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return Err(FailureReason::ProfileInvalid);
    }
    // The launcher owns the descriptor, which closes before the target starts.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|_| FailureReason::ProfileInvalid)?;
    Ok(bytes)
}

fn read_profile_file(path: &Path) -> Result<Vec<u8>, FailureReason> {
    let bytes = std::fs::read(path).map_err(|_| FailureReason::ProfileInvalid)?;
    let _ = std::fs::remove_file(path);
    Ok(bytes)
}

fn check_version(bytes: &[u8]) -> Result<(), FailureReason> {
    #[derive(serde::Deserialize)]
    struct Version {
        v: u32,
    }
    let version: Version =
        serde_json::from_slice(bytes).map_err(|_| FailureReason::ProfileInvalid)?;
    if version.v != SANDBOX_PROFILE_VERSION {
        return Err(FailureReason::ProfileVersionMismatch);
    }
    Ok(())
}

fn decode_profile(bytes: &[u8]) -> Result<SandboxProfile, FailureReason> {
    check_version(bytes)?;
    serde_json::from_slice(bytes).map_err(|_| FailureReason::ProfileInvalid)
}

fn write_reason(fd: RawFd, reason: FailureReason) -> io::Result<()> {
    write_marker_fd(fd, format!("{}\n", reason.code()).as_bytes())
}

fn write_marker_fd(fd: RawFd, bytes: &[u8]) -> io::Result<()> {
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // Keep ownership with the launcher; the write does not close the descriptor.
    let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
    file.write_all(bytes)
}

fn verify_denies(paths: &[PathBuf]) -> Result<(), FailureReason> {
    for path in paths {
        // A missing file, or an unexpected error, does not prove a deny.
        if !File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)
            .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
        {
            return Err(FailureReason::DenyCheckFailed);
        }
    }
    Ok(())
}

fn exec_target(args: &LaunchArgs, mut command: Command) -> Result<(), FailureReason> {
    use std::os::unix::process::CommandExt;

    fds::inherit_on_exec(&args.keep_fds).map_err(|_| FailureReason::RuleRejected)?;
    let _ = command.exec();
    Err(FailureReason::TargetExecFailed)
}

#[cfg(target_os = "linux")]
fn landlock_error(error: landlock_backend::ApplyError) -> FailureReason {
    match error {
        landlock_backend::ApplyError::Unavailable(_) => FailureReason::LandlockUnavailable,
        landlock_backend::ApplyError::Rule(_) => FailureReason::RuleRejected,
    }
}

#[cfg(target_os = "linux")]
fn apply_linux_sandbox(
    profile: &SandboxProfile,
    exact_write_denies: &[PathBuf],
) -> Result<(), FailureReason> {
    let applied = landlock_backend::apply(profile, exact_write_denies).map_err(landlock_error)?;
    emit_linux_warning(profile, &applied);
    verify_denies(&profile.must_be_denied_after_apply)
}

#[cfg(target_os = "linux")]
fn emit_linux_warning(profile: &SandboxProfile, applied: &landlock_backend::AppliedLandlock) {
    if profile.scope_signals {
        let scope = if applied.signal_scope_enforced {
            "same_command"
        } else {
            "not_enforced"
        };
        eprintln!("sandbox-launch: signal_scope={scope}");
    }
    let mut unenforced = Vec::new();
    if profile.reads == ReadPolicy::DenyList {
        for path in applied
            .unenforced_reads
            .iter()
            .chain(&profile.data_policy.deny)
        {
            unenforced.push(format!("read:{}", path.display()));
        }
        for path in profile
            .write_deny
            .iter()
            .chain(&profile.write_deny_nested)
            .chain(&profile.data_policy.deny)
        {
            unenforced.push(format!("write:{}", path.display()));
        }
    } else {
        let write_roots = profile.write_allow_roots();
        use crate::profile::read_split::paths_overlap;
        for path in &profile.write_deny_nested {
            if write_roots.iter().any(|root| paths_overlap(path, root)) {
                unenforced.push(format!("write:{}", path.display()));
            }
        }
    }
    for path in &profile.deny_prefixes {
        unenforced.push(format!("prefix:{}*", path.display()));
    }
    if !profile.socket_deny.is_empty() || profile.socket_scope.is_some() {
        unenforced.push("unix_socket_connect".into());
    }
    if !profile.loopback_tcp_connect_deny.is_empty() {
        unenforced.push("loopback_tcp_connect_deny".into());
    }
    if applied.yama_same_uid_exposed {
        unenforced.push("proc_same_uid_exposure".into());
    }
    if !unenforced.is_empty() {
        eprintln!(
            "sandbox-launch: reads={} backend=landlock unenforced=[{}]",
            profile.reads,
            unenforced.join(",")
        );
    }
}
