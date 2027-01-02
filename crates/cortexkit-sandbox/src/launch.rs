use crate::profile::{require_nested_profile_objects, Named, ProfileV2, PROFILE_ENVELOPE_VERSION};
use crate::{
    FailureReason, NativeBackend, SandboxOptionalRules, SandboxProfile, SANDBOX_PROFILE_VERSION,
};
#[cfg(target_os = "linux")]
use crate::{NetworkPolicy, ReadPolicy, SignalScope};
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
mod hooks;
use hooks::DefaultHooks;
pub use hooks::{
    AppliedChecks, DenyChecks, HookError, InnerFailure, LaunchError, LaunchEvent, LaunchFailure,
    LaunchHooks, LaunchPhase, MountPlan, ReasonDelivery,
};
#[cfg(target_os = "linux")]
mod key_filter;
#[cfg(target_os = "linux")]
pub mod landlock_backend;
#[cfg(target_os = "linux")]
mod local_sockets;
#[cfg(test)]
mod parity;
#[cfg(any(target_os = "macos", test, feature = "test-support"))]
pub(super) mod seatbelt;
#[cfg(target_os = "linux")]
pub(super) mod system_calls;
#[cfg(all(target_os = "linux", any(test, feature = "test-support")))]
pub mod test_support;
#[cfg(target_os = "linux")]
mod truncate_filter;

#[cfg(feature = "test-support")]
pub use seatbelt::{
    render_profile as render_seatbelt, render_profile_v2 as render_seatbelt_v2,
    render_profile_with_exec as render_seatbelt_with_exec,
};

#[cfg(target_os = "linux")]
pub(super) fn probe_native() -> crate::NativeSupport {
    let abi = landlock_backend::native_abi();
    let required = landlock_backend::REQUIRED_WRITE_ABI as u32;
    let backend = bubblewrap::probe_native().and_then(|fallback| {
        if abi.is_none_or(|abi| abi < required) {
            return Err(FailureReason::LandlockUnavailable);
        }
        Ok(if fallback.is_some() {
            NativeBackend::Landlock
        } else {
            NativeBackend::Bubblewrap
        })
    });
    crate::NativeSupport {
        backend,
        effective_landlock_abi: abi,
        required_landlock_abi: Some(required),
        signal_scope: if abi.is_some_and(|abi| abi >= landlock_backend::SIGNAL_ABI as u32) {
            SignalScope::SameCommand
        } else {
            SignalScope::NotEnforced
        },
    }
}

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
    run(
        LaunchArgs::parse(args, allow_profile_file, false),
        reentry_prefix,
        None,
        &[],
        &mut DefaultHooks,
    )
    .map_err(|error| error.reason)
}

/// Apply confinement and exec with caller-supplied hooks. Start with `Outer`;
/// the same executable is called again with the re-entry prefix followed by
/// `--bwrap-inner` and must opt into `Inner` with its own hooks. An explicit
/// phase that does not match the arguments is refused.
///
/// On failure, return the exit code in [`LaunchFailure`] and never retry in
/// this process. Outer calls `on_inner_failure` for a reported Inner failure
/// or an exit before the setup acknowledgement. Only the failing process's
/// `on_failure` sees its local diagnostic.
///
/// `reasons` explicitly selects whether `--failure-fd` is required or forbidden.
/// Start the re-entered launcher with the same reason delivery mode. In `Caller`
/// mode its private `--setup-fd` signals setup success or refusal, never a
/// reason code. Open `caller_fds` (all at least 3) stay available in the
/// current launcher and are marked close-on-exec. They must be distinct from
/// the profile, failure, setup and kept descriptors; they never reach another
/// launcher or the target.
///
/// # Safety
/// Use only in a dedicated, single-threaded launcher. The process must own all
/// inherited descriptors, and no Rust object may still own one of the raw
/// descriptors passed in the arguments or closed by the sweep. The arguments
/// (including reserved internal flags) and hooks must come from the trusted caller.
/// Ownership of `caller_fds` remains with the caller; keep them open while the
/// launcher may use them, and do not clear their close-on-exec flag in a hook.
pub unsafe fn run_launcher_with(
    args: impl IntoIterator<Item = OsString>,
    reentry_prefix: &[OsString],
    allow_profile_file: bool,
    phase: LaunchPhase,
    reasons: ReasonDelivery,
    caller_fds: &[RawFd],
    hooks: &mut dyn LaunchHooks,
) -> Result<(), LaunchFailure> {
    run(
        LaunchArgs::parse(
            args,
            allow_profile_file,
            phase == LaunchPhase::Inner && reasons == ReasonDelivery::Caller,
        ),
        reentry_prefix,
        Some((phase, reasons)),
        caller_fds,
        hooks,
    )
}

fn run(
    (args, validation): (LaunchArgs, Result<(), Rejected>),
    reentry_prefix: &[OsString],
    requested: Option<(LaunchPhase, ReasonDelivery)>,
    caller_fds: &[RawFd],
    hooks: &mut dyn LaunchHooks,
) -> Result<(), LaunchFailure> {
    let argv_phase = args.phase();
    let (phase, reasons) = requested.unwrap_or((argv_phase, ReasonDelivery::FailureFd));
    let result = validation
        .and_then(|()| {
            if phase != argv_phase {
                return Err(Rejected::invalid(
                    "launcher phase does not match the re-entry arguments",
                ));
            }
            if requested.is_some() {
                args.validate_reason_delivery(phase, reasons)?;
            }
            args.validate_caller_fds(caller_fds)
        })
        .map_err(Fault::from)
        .and_then(|()| {
            launch(
                &args,
                reentry_prefix,
                hooks,
                requested.is_some(),
                reasons,
                caller_fds,
            )
        });
    result.map_err(|fault| {
        let report = |rejection: Rejected, hooks: &mut dyn LaunchHooks| {
            let error = LaunchError {
                reason: rejection.reason,
                phase,
                detail: rejection.detail,
            };
            LaunchFailure {
                reason: error.reason,
                exit_code: hooks.on_failure(&error),
            }
        };
        let failure = match fault {
            Fault::Local(rejection) => report(rejection, hooks),
            #[cfg(target_os = "linux")]
            Fault::Inner(failure) => failure,
            #[cfg(target_os = "linux")]
            Fault::AfterPipeClosed(rejection) => {
                let failure = report(rejection, hooks);
                if requested.is_none() {
                    // The legacy supervisor exits silently if waiting fails
                    // after it has already signaled successful setup by EOF.
                    std::process::exit(crate::SANDBOX_UNAVAILABLE_EXIT_CODE);
                }
                return failure;
            }
        };
        if let Some(fd) = args
            .failure_fd
            .filter(|fd| reasons == ReasonDelivery::FailureFd && !caller_fds.contains(fd))
        {
            let _ = write_reason(fd, failure.reason);
        }
        #[cfg(target_os = "linux")]
        if reasons == ReasonDelivery::Caller
            && phase == LaunchPhase::Inner
            && failure.reason != FailureReason::TargetExecFailed
        {
            if let Some(fd) = args.setup_fd.filter(|fd| {
                args.failure_fd.is_none()
                    && Some(*fd) != args.profile_fd
                    && !args.keep_fds.contains(fd)
                    && !caller_fds.contains(fd)
            }) {
                bubblewrap::mark_setup_failure(fd);
            }
        }
        failure
    })
}

#[derive(Debug)]
struct Rejected {
    reason: FailureReason,
    detail: String,
}

impl Rejected {
    fn new(reason: FailureReason, detail: impl std::fmt::Display) -> Self {
        Self {
            reason,
            detail: detail.to_string(),
        }
    }

    fn invalid(detail: impl std::fmt::Display) -> Self {
        Self::new(FailureReason::ProfileInvalid, detail)
    }

    fn rule(detail: impl std::fmt::Display) -> Self {
        Self::new(FailureReason::RuleRejected, detail)
    }
}

#[derive(Debug)]
enum Fault {
    Local(Rejected),
    #[cfg(target_os = "linux")]
    Inner(LaunchFailure),
    #[cfg(target_os = "linux")]
    AfterPipeClosed(Rejected),
}

impl From<Rejected> for Fault {
    fn from(error: Rejected) -> Self {
        Self::Local(error)
    }
}

fn launch(
    args: &LaunchArgs,
    reentry_prefix: &[OsString],
    hooks: &mut dyn LaunchHooks,
    defer_mount_assertions: bool,
    reasons: ReasonDelivery,
    caller_fds: &[RawFd],
) -> Result<(), Fault> {
    for &fd in caller_fds {
        fds::set_cloexec(fd, true).map_err(|error| {
            Rejected::invalid(format!("cannot seal caller descriptor {fd}: {error}"))
        })?;
    }
    for &fd in &args.keep_fds {
        fds::set_cloexec(fd, true).map_err(|error| {
            Rejected::invalid(format!("cannot seal kept descriptor {fd}: {error}"))
        })?;
    }
    if let Some(fd) = args.channel_fd() {
        fds::set_cloexec(fd, true).map_err(|error| {
            let channel = if args.setup_fd.is_some() {
                "setup"
            } else {
                "failure"
            };
            Rejected::invalid(format!("cannot seal {channel} descriptor: {error}"))
        })?;
    }
    // The profile names a descriptor of its own, so it is read before the others
    // are closed.
    let launch_profile = match args.phase() {
        LaunchPhase::Outer => Some(read_launch_profile(args)?),
        LaunchPhase::Inner => None,
    };
    #[cfg(target_os = "linux")]
    let announced = seal_announced_channel(args, launch_profile.as_ref(), caller_fds)?;
    #[cfg(not(target_os = "linux"))]
    let announced: Option<RawFd> = None;
    let mut callers = caller_fds.to_vec();
    callers.extend(announced);
    fds::close_inherited(args.profile_fd, args.channel_fd(), &args.keep_fds, &callers)
        .map_err(|error| Rejected::rule(format!("cannot close inherited descriptors: {error}")))?;

    let Some(LaunchProfile { profile, mut rules }) = launch_profile else {
        #[cfg(target_os = "linux")]
        {
            let service = bubblewrap::apply_inner(args, hooks)?;
            return exec_target(args, args.target_command(), service, hooks).map_err(Into::into);
        }
        #[cfg(not(target_os = "linux"))]
        unreachable!("only Linux re-enters the launcher");
    };
    #[cfg(target_os = "linux")]
    if profile.linux_mounts.is_some() {
        let profile = canonicalize_mount_profile(profile, defer_mount_assertions)?;
        canonicalize_rules(&profile, &mut rules)?;
        return bubblewrap::launch(
            args,
            LaunchProfile { profile, rules },
            reentry_prefix,
            hooks,
            defer_mount_assertions,
            reasons,
        );
    }

    let profile = profile
        .canonicalize_for_launch()
        .map_err(Rejected::invalid)?;
    canonicalize_rules(&profile, &mut rules)?;
    let _ = (reentry_prefix, defer_mount_assertions, reasons);
    #[cfg(target_os = "macos")]
    {
        hooks.report(&LaunchEvent::BackendSelected {
            backend: NativeBackend::Seatbelt,
        });
        let (command, exec_reads) = if profile.enforce_macos_read_allow_list {
            seatbelt::prepare_target(&args.command)
                .map_err(|error| target_exec_error(&args.command[0], error))?
        } else {
            (args.target_command(), Vec::new())
        };
        seatbelt::apply_with(
            &profile,
            rules.as_ref(),
            &exec_reads,
            hooks,
            seatbelt::apply_native,
        )?;
        exec_target(args, command).map_err(Into::into)
    }
    #[cfg(target_os = "linux")]
    {
        if profile.network == NetworkPolicy::Off {
            return Err(Rejected::new(
                FailureReason::NetworkOffUnenforceable,
                "direct Landlock cannot isolate the network",
            )
            .into());
        }
        hooks.report(&LaunchEvent::BackendSelected {
            backend: NativeBackend::Landlock,
        });
        let local_sockets =
            apply_linux_sandbox(&profile, &[], rules.as_ref(), &args.keep_fds, hooks)?;
        exec_target(args, args.target_command(), local_sockets, hooks).map_err(Into::into)
    }
}

fn read_launch_profile(args: &LaunchArgs) -> Result<LaunchProfile, Rejected> {
    let bytes = if let Some(fd) = args.profile_fd {
        read_profile_fd(fd)
    } else {
        read_profile_file(
            args.profile_file
                .as_deref()
                .expect("validated profile source"),
        )
    }?;
    decode_profile(&bytes)
}

/// Check the channel for announced connections as the other descriptors of the
/// launcher are checked, and keep it from every program that the launcher starts.
#[cfg(target_os = "linux")]
fn seal_announced_channel(
    args: &LaunchArgs,
    launch_profile: Option<&LaunchProfile>,
    caller_fds: &[RawFd],
) -> Result<Option<RawFd>, Rejected> {
    let rules = launch_profile.and_then(|profile| profile.rules.as_ref());
    let Some(fd) = local_sockets::channel(rules) else {
        return Ok(None);
    };
    args.validate_caller_fds(&[fd])?;
    if caller_fds.contains(&fd) {
        return Err(Rejected::invalid(format!(
            "caller descriptor {fd} is also the channel for announced sockets"
        )));
    }
    fds::set_cloexec(fd, true).map_err(|error| {
        Rejected::invalid(format!(
            "cannot seal announced socket channel {fd}: {error}"
        ))
    })?;
    Ok(Some(fd))
}

#[cfg(target_os = "linux")]
fn canonicalize_mount_profile(
    mut profile: SandboxProfile,
    defer_mount_assertions: bool,
) -> Result<SandboxProfile, Rejected> {
    let pending =
        defer_mount_assertions.then(|| std::mem::take(&mut profile.denied_when_mounts_apply));
    let mut profile = profile
        .canonicalize_for_launch()
        .map_err(Rejected::invalid)?;
    if let Some(paths) = pending {
        profile.denied_when_mounts_apply = paths;
    }
    Ok(profile)
}

fn check_denies(hooks: &dyn LaunchHooks, checks: &AppliedChecks<'_>) -> Result<(), Rejected> {
    if hooks.deny_checks() == DenyChecks::Library {
        verify_denies(checks.must_be_denied)?;
        if let Some(paths) = checks.denied_when_mounts_apply {
            verify_denies(paths)?;
        }
    }
    Ok(())
}

fn after_apply(hooks: &mut dyn LaunchHooks, checks: &AppliedChecks<'_>) -> Result<(), Rejected> {
    hooks
        .after_apply(checks)
        .map_err(|error| Rejected::new(FailureReason::DenyCheckFailed, error))
}

#[derive(Debug, Default)]
struct LaunchArgs {
    #[cfg(target_os = "linux")]
    bwrap_inner: bool,
    profile_fd: Option<RawFd>,
    profile_file: Option<PathBuf>,
    failure_fd: Option<RawFd>,
    setup_fd: Option<RawFd>,
    keep_fds: Vec<RawFd>,
    command: Vec<OsString>,
}

impl LaunchArgs {
    fn channel_fd(&self) -> Option<RawFd> {
        self.failure_fd.or(self.setup_fd)
    }

    fn validate_reason_delivery(
        &self,
        phase: LaunchPhase,
        reasons: ReasonDelivery,
    ) -> Result<(), Rejected> {
        match reasons {
            ReasonDelivery::FailureFd if self.failure_fd.is_none() => {
                Err(Rejected::invalid("reason delivery requires --failure-fd"))
            }
            ReasonDelivery::Caller if self.failure_fd.is_some() => Err(Rejected::invalid(
                "--failure-fd is forbidden with caller-owned reason delivery",
            )),
            ReasonDelivery::Caller if phase == LaunchPhase::Inner && self.setup_fd.is_none() => {
                Err(Rejected::invalid(
                    "bubblewrap re-entry requires --setup-fd with caller-owned reason delivery",
                ))
            }
            _ => Ok(()),
        }
    }

    fn validate_caller_fds(&self, caller_fds: &[RawFd]) -> Result<(), Rejected> {
        for &fd in caller_fds {
            if fd < 3
                || Some(fd) == self.profile_fd
                || Some(fd) == self.failure_fd
                || Some(fd) == self.setup_fd
                || self.keep_fds.contains(&fd)
            {
                return Err(Rejected::invalid(format!(
                    "caller descriptor {fd} conflicts with a launcher, kept or stdio descriptor"
                )));
            }
        }
        Ok(())
    }

    fn phase(&self) -> LaunchPhase {
        #[cfg(target_os = "linux")]
        if self.bwrap_inner {
            return LaunchPhase::Inner;
        }
        LaunchPhase::Outer
    }

    fn parse(
        args: impl IntoIterator<Item = OsString>,
        allow_profile_file: bool,
        allow_setup_fd: bool,
    ) -> (Self, Result<(), Rejected>) {
        let mut parsed = Self::default();
        let mut args = args.into_iter().peekable();
        let mut error = None;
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
                    if parsed.profile_fd.is_none() {
                        error.get_or_insert_with(|| {
                            Rejected::invalid(
                                "--profile-fd requires an open descriptor number (at least 3)",
                            )
                        });
                    }
                }
                "--failure-fd" if parsed.failure_fd.is_none() => {
                    parsed.failure_fd = parse_fd(value());
                    if parsed.failure_fd.is_none() {
                        error.get_or_insert_with(|| {
                            Rejected::invalid(
                                "--failure-fd requires an open descriptor number (at least 3)",
                            )
                        });
                    }
                }
                "--setup-fd"
                    if cfg!(target_os = "linux") && allow_setup_fd && parsed.setup_fd.is_none() =>
                {
                    parsed.setup_fd = parse_fd(value());
                    if parsed.setup_fd.is_none() {
                        error.get_or_insert_with(|| {
                            Rejected::invalid(
                                "--setup-fd requires an open descriptor number (at least 3)",
                            )
                        });
                    }
                }
                "--keep-fd" => match parse_fd(value()) {
                    Some(fd) => parsed.keep_fds.push(fd),
                    None => {
                        error.get_or_insert_with(|| {
                            Rejected::invalid(
                                "--keep-fd requires an open descriptor number (at least 3)",
                            )
                        });
                    }
                },
                "--profile-file" if allow_profile_file && parsed.profile_file.is_none() => {
                    parsed.profile_file = value().map(PathBuf::from);
                    if parsed.profile_file.is_none() {
                        error.get_or_insert_with(|| {
                            Rejected::invalid("--profile-file requires a path")
                        });
                    }
                }
                #[cfg(target_os = "linux")]
                "--bwrap-inner" if !parsed.bwrap_inner && arg == "--bwrap-inner" => {
                    parsed.bwrap_inner = true;
                }
                _ => {
                    error.get_or_insert_with(|| {
                        Rejected::invalid(format!("unexpected launcher option: {arg:?}"))
                    });
                }
            }
        }
        if parsed.profile_fd.is_some() && parsed.profile_fd == parsed.failure_fd {
            // Do not write to the profile input if it was also named as output.
            parsed.failure_fd = None;
            error.get_or_insert_with(|| {
                Rejected::invalid("profile and failure descriptors must be distinct")
            });
        }
        if parsed.setup_fd.is_some()
            && (parsed.setup_fd == parsed.profile_fd || parsed.failure_fd.is_some())
        {
            error.get_or_insert_with(|| Rejected::invalid("setup descriptor must be distinct from the profile descriptor and may not accompany a failure descriptor"));
        }
        parsed.keep_fds.sort_unstable();
        if parsed.keep_fds.windows(2).any(|pair| pair[0] == pair[1])
            || parsed
                .keep_fds
                .iter()
                .any(|&fd| Some(fd) == parsed.profile_fd || Some(fd) == parsed.channel_fd())
        {
            error.get_or_insert_with(|| Rejected::invalid("kept descriptors must be distinct from each other and the profile and failure descriptors"));
        }
        if parsed.profile_fd.is_some() == parsed.profile_file.is_some() {
            error
                .get_or_insert_with(|| Rejected::invalid("exactly one profile source is required"));
        }
        if parsed
            .command
            .first()
            .is_none_or(|command| command.is_empty())
        {
            error.get_or_insert_with(|| Rejected::invalid("missing target command after --"));
        }
        (parsed, error.map_or(Ok(()), Err))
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

fn read_profile_fd(fd: RawFd) -> Result<Vec<u8>, Rejected> {
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return Err(Rejected::invalid(format!(
            "sandbox profile fd {fd} is not open: {}",
            io::Error::last_os_error()
        )));
    }
    // The launcher owns the descriptor, which closes before the target starts.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|error| {
        Rejected::invalid(format!("failed to read sandbox profile fd {fd}: {error}"))
    })?;
    Ok(bytes)
}

fn read_profile_file(path: &Path) -> Result<Vec<u8>, Rejected> {
    let bytes = std::fs::read(path).map_err(|error| {
        Rejected::invalid(format!(
            "failed to read sandbox profile file {}: {error}",
            path.display()
        ))
    })?;
    let _ = std::fs::remove_file(path);
    Ok(bytes)
}

fn version_mismatch(version: u32) -> Rejected {
    Rejected::new(
        FailureReason::ProfileVersionMismatch,
        format!(
            "unsupported sandbox profile version {version}; expected {SANDBOX_PROFILE_VERSION}"
        ),
    )
}

fn profile_json_error(error: serde_json::Error) -> Rejected {
    Rejected::invalid(format!("invalid sandbox profile JSON: {error}"))
}

#[derive(Clone, Debug)]
struct LaunchProfile {
    profile: SandboxProfile,
    rules: Option<SandboxOptionalRules>,
}

fn decode_profile(bytes: &[u8]) -> Result<LaunchProfile, Rejected> {
    #[derive(serde::Deserialize)]
    struct Version {
        v: u32,
    }
    let version: Version = serde_json::from_slice(bytes).map_err(profile_json_error)?;
    // Dispatch by the declared version. Malformed v2 must not be interpreted
    // as a v1 policy that omits its restrictions.
    match version.v {
        SANDBOX_PROFILE_VERSION => Ok(LaunchProfile {
            profile: serde_json::from_slice(bytes).map_err(profile_json_error)?,
            rules: None,
        }),
        PROFILE_ENVELOPE_VERSION => {
            let Named(envelope): Named<ProfileV2> =
                serde_json::from_slice(bytes).map_err(profile_json_error)?;
            require_nested_profile_objects(bytes).map_err(profile_json_error)?;
            let profile = envelope.profile.0;
            if profile.v != SANDBOX_PROFILE_VERSION {
                return Err(version_mismatch(profile.v));
            }
            Ok(LaunchProfile { profile, rules: Some(envelope.rules.0) })
        }
        unsupported => Err(Rejected::new(
            FailureReason::ProfileVersionMismatch,
            format!("unsupported sandbox launch version {unsupported}; expected {SANDBOX_PROFILE_VERSION} or {PROFILE_ENVELOPE_VERSION}"),
        )),
    }
}

fn canonicalize_rules(
    profile: &SandboxProfile,
    rules: &mut Option<SandboxOptionalRules>,
) -> Result<(), Rejected> {
    if let Some(rules) = rules {
        rules.canonicalize(profile).map_err(Rejected::invalid)?;
    }
    Ok(())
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

fn verify_denies(paths: &[PathBuf]) -> Result<(), Rejected> {
    for path in paths {
        // A missing file, or an unexpected error, does not prove a deny.
        let result = File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path);
        let detail = match result {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => continue,
            Err(error) => error.to_string(),
            Ok(_) => "read open succeeded".into(),
        };
        return Err(Rejected::new(
            FailureReason::DenyCheckFailed,
            format!("deny check for {} failed: {detail}", path.display()),
        ));
    }
    Ok(())
}

fn target_exec_error(program: &std::ffi::OsStr, error: impl std::fmt::Display) -> Rejected {
    Rejected::new(
        FailureReason::TargetExecFailed,
        format!(
            "failed to exec target {}: {error}",
            program.to_string_lossy()
        ),
    )
}

fn exec_target(
    args: &LaunchArgs,
    mut command: Command,
    #[cfg(target_os = "linux")] local_sockets: Option<local_sockets::LocalSockets>,
    #[cfg(target_os = "linux")] hooks: &mut dyn LaunchHooks,
) -> Result<(), Rejected> {
    use std::os::unix::process::CommandExt;

    // Both Linux entry points apply Landlock before arriving here. Fork the
    // service now so it cannot perform a path operation the target's Landlock
    // domain would refuse. Only the process that becomes the target goes on.
    #[cfg(target_os = "linux")]
    let local_sockets = local_sockets
        .map(|local_sockets| local_sockets.start(args, hooks))
        .transpose()?;
    fds::inherit_on_exec(&args.keep_fds)
        .map_err(|error| Rejected::rule(format!("cannot inherit kept descriptors: {error}")))?;
    // Both ways to a command on Linux end here, inside bubblewrap or without it.
    #[cfg(target_os = "linux")]
    {
        key_filter::install().map_err(|error| {
            Rejected::rule(format!("cannot close the kernel's key memory: {error}"))
        })?;
        if let Some(local_sockets) = local_sockets {
            local_sockets.install()?;
        }
        if args.bwrap_inner {
            bubblewrap::acknowledge_setup(args)?;
        }
    }
    Err(target_exec_error(&args.command[0], command.exec()))
}

#[cfg(target_os = "linux")]
fn landlock_error(error: landlock_backend::ApplyError) -> Rejected {
    let reason = match &error {
        landlock_backend::ApplyError::Unavailable(_) => FailureReason::LandlockUnavailable,
        landlock_backend::ApplyError::Rule(_) => FailureReason::RuleRejected,
    };
    Rejected::new(reason, format!("failed to apply Landlock ruleset: {error}"))
}

#[cfg(target_os = "linux")]
fn apply_linux_sandbox(
    profile: &SandboxProfile,
    exact_write_denies: &[PathBuf],
    rules: Option<&SandboxOptionalRules>,
    keep_fds: &[RawFd],
    hooks: &mut dyn LaunchHooks,
) -> Result<Option<local_sockets::LocalSockets>, Rejected> {
    if rules.is_some_and(|rules| !rules.read_only_files.is_empty()) {
        return Err(Rejected::rule(
            "read_only_files requires a bubblewrap read-only bind",
        ));
    }
    let mut local_sockets = local_sockets::LocalSockets::prepare(rules, keep_fds)?;
    let applied = landlock_backend::apply(profile, exact_write_denies).map_err(landlock_error)?;
    if let Some(local_sockets) = &mut local_sockets {
        local_sockets.scope_abstract()?;
    }
    let delete_applied = rules
        .and_then(|rules| rules.delete.as_ref())
        .filter(|rule| !rule.is_empty())
        .map(|_| {
            local_sockets
                .as_ref()
                .is_some_and(local_sockets::LocalSockets::serves_deletes)
        });
    report_landlock(
        profile,
        &applied,
        rules,
        delete_applied == Some(false),
        hooks,
    );
    if let Some(local_sockets) = local_sockets
        .as_ref()
        .filter(|_| rules.is_some_and(|rules| rules.local_sockets.is_some()))
    {
        hooks.report(&LaunchEvent::LocalSockets {
            served: local_sockets.served(),
        });
    }
    if let Some(applied) = delete_applied {
        hooks.report(&LaunchEvent::DeleteProtection { applied });
    }
    let checks = AppliedChecks::new(profile, false);
    check_denies(hooks, &checks)?;
    after_apply(hooks, &checks)?;
    Ok(local_sockets)
}

#[cfg(target_os = "linux")]
fn report_landlock(
    profile: &SandboxProfile,
    applied: &landlock_backend::AppliedLandlock,
    rules: Option<&SandboxOptionalRules>,
    delete_unenforced: bool,
    hooks: &mut dyn LaunchHooks,
) {
    if profile.scope_signals {
        let scope = if applied.signal_scope_enforced {
            SignalScope::SameCommand
        } else {
            SignalScope::NotEnforced
        };
        hooks.report(&LaunchEvent::SignalScope {
            backend: NativeBackend::Landlock,
            scope,
        });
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
    if !profile.socket_deny.is_empty()
        || profile.socket_scope.is_some()
        || rules.is_some_and(|rules| !rules.nested_socket_scopes.is_empty())
    {
        unenforced.push("unix_socket_connect".into());
    }
    if !profile.loopback_tcp_connect_deny.is_empty() {
        unenforced.push("loopback_tcp_connect_deny".into());
    }
    if rules.is_some_and(|rules| !rules.loopback_tcp_connect_allow.is_empty()) {
        unenforced.push("loopback_tcp_connect_allow".into());
    }
    if rules.is_some_and(|rules| {
        rules.app_launch_open_under_landlock(&crate::profile::session::SessionDirs::of_launcher())
    }) {
        unenforced.push("app_launch".into());
    }
    if applied.yama_same_uid_exposed {
        unenforced.push("proc_same_uid_exposure".into());
    }
    if delete_unenforced {
        unenforced.push("delete".into());
    }
    hooks.report(&LaunchEvent::LandlockReport {
        profile,
        effective_abi: applied.effective_abi as u32,
        required_abi: landlock_backend::REQUIRED_WRITE_ABI as u32,
        unenforced: &unenforced,
    });
}

#[cfg(test)]
#[test]
fn caller_descriptors_cannot_alias_any_other_launcher_channel() {
    let args = LaunchArgs {
        profile_fd: Some(3),
        failure_fd: Some(4),
        setup_fd: Some(5),
        keep_fds: vec![6],
        ..Default::default()
    };
    for fd in [-1, 0, 1, 2, 3, 4, 5, 6] {
        let error = args.validate_caller_fds(&[fd]).unwrap_err();
        assert_eq!(error.reason, FailureReason::ProfileInvalid, "fd {fd}");
    }
    args.validate_caller_fds(&[7]).unwrap();
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn sandbox_v2_direct_reports_unsupported_network_rules() {
    struct Hooks(Vec<String>);
    impl LaunchHooks for Hooks {
        fn report(&mut self, event: &LaunchEvent<'_>) {
            if let LaunchEvent::LandlockReport { unenforced, .. } = event {
                self.0 = unenforced.to_vec();
            }
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let mut profile = SandboxProfile::build(
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        vec![],
        temp.path().to_owned(),
    )
    .unwrap();
    profile.loopback_tcp_connect_deny = vec![4100];
    let rules = SandboxOptionalRules {
        nested_socket_scopes: vec![crate::NestedSocketScope::new(
            profile.temp_dir.clone(),
            "call-",
            "endpoint.sock",
            vec![],
        )],
        loopback_tcp_connect_allow: vec![4200],
        deny_app_launch: true,
        ..Default::default()
    };
    let applied = landlock_backend::AppliedLandlock {
        effective_abi: landlock::ABI::V3,
        partially_enforced: false,
        yama_same_uid_exposed: false,
        signal_scope_enforced: false,
        unenforced_reads: vec![],
    };
    let mut hooks = Hooks(vec![]);
    report_landlock(&profile, &applied, Some(&rules), false, &mut hooks);
    assert_eq!(
        hooks.0,
        [
            "unix_socket_connect",
            "loopback_tcp_connect_deny",
            "loopback_tcp_connect_allow",
            "app_launch"
        ]
    );
}
