use crate::{
    FailureReason, LinuxMountPolicy, NativeBackend, ReadPolicy, SandboxProfile, SignalScope,
};
use std::path::{Path, PathBuf};
use std::process::{ExitCode, ExitStatus};

/// Which invocation of the dedicated launcher is running.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum LaunchPhase {
    Outer,
    Inner,
}

/// Who delivers pre-exec failure reasons to the launcher's supervisor.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReasonDelivery {
    /// Require `--failure-fd` in `run_launcher_with` and write reason codes there.
    #[default]
    FailureFd,
    /// Forbid `--failure-fd`. The library writes no reason codes; caller hooks
    /// own failure reporting. A bubblewrap child signals setup success or
    /// refusal on a private pipe without sending a reason code.
    Caller,
}

/// Who verifies the profile's required deny assertions after applying rules.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum DenyChecks {
    #[default]
    Library,
    /// The caller must verify every path listed in [`AppliedChecks`] from
    /// `after_apply`. An error refuses the launch. All native rules are still
    /// rendered and applied; only the library's checks are skipped.
    Caller,
}

/// The deny assertions applicable to this launch, after backend selection.
#[derive(Debug)]
#[non_exhaustive]
pub struct AppliedChecks<'a> {
    pub must_be_denied: &'a [PathBuf],
    /// `None` when bubblewrap did not apply mounts, including direct fallback.
    pub denied_when_mounts_apply: Option<&'a [PathBuf]>,
}

impl<'a> AppliedChecks<'a> {
    pub(super) fn new(profile: &'a SandboxProfile, mounts_applied: bool) -> Self {
        Self {
            must_be_denied: &profile.must_be_denied_after_apply,
            denied_when_mounts_apply: mounts_applied.then_some(&profile.denied_when_mounts_apply),
        }
    }
}

/// The selected mount policy before the filesystem snapshot. Mount-only
/// assertions in `profile().denied_when_mounts_apply` are still as declared.
pub struct MountPlan<'a> {
    pub(super) profile: &'a SandboxProfile,
}

impl MountPlan<'_> {
    pub fn profile(&self) -> &SandboxProfile {
        self.profile
    }

    pub fn policy(&self) -> &LinuxMountPolicy {
        self.profile
            .linux_mounts
            .as_ref()
            .expect("selected mount policy")
    }
}

/// A launcher status report. Failure diagnostics are not included.
#[derive(Debug)]
#[non_exhaustive]
pub enum LaunchEvent<'a> {
    BackendSelected {
        backend: NativeBackend,
    },
    Fallback {
        cause: FailureReason,
        reads: ReadPolicy,
        dropped: &'a [String],
    },
    MountReport {
        backend: NativeBackend,
        profile: &'a SandboxProfile,
        unenforced: &'a [String],
    },
    /// Requested `user_owned_files` that aren't shown as the user's own, each as
    /// `user_owned_file_<reason>:<path>`. Sent after `MountReport`, and only if
    /// there are any. They aren't in `unenforced` because nothing is
    /// unprotected: the target sees the path as if it had not been listed.
    UserOwnedFilesSkipped {
        skipped: &'a [String],
    },
    LandlockReport {
        profile: &'a SandboxProfile,
        effective_abi: u32,
        required_abi: u32,
        unenforced: &'a [String],
    },
    SignalScope {
        backend: NativeBackend,
        scope: SignalScope,
    },
    /// The rule `local_sockets` applies. `served` says whether a service carries
    /// out the target's connections to listed sockets. It is false where Yama's
    /// `ptrace_scope` forbids the service to read the target's memory. Then the
    /// target can't make a Unix socket at all but a connected pair; other network
    /// connections go on as usual.
    LocalSockets {
        served: bool,
    },
    /// Whether a requested delete rule is in force. Linux runs without the
    /// rule if the kernel lacks killable seccomp notification waits or forbids
    /// the service from inspecting the target (`ptrace_scope` 2 or 3).
    DeleteProtection {
        applied: bool,
    },
    /// Linux only, when the target exits. An entry is reported only when the
    /// delete rule refused it, not when another restriction or Unix permissions
    /// did so. The first entry is chosen in the service's order of refusal.
    DeleteRefusals {
        count: u64,
        first: &'a Path,
    },
}

/// A refusal from a caller hook. Its diagnostic stays in the failing process.
#[derive(Debug)]
pub struct HookError(String);

impl HookError {
    pub fn new(detail: impl Into<String>) -> Self {
        Self(detail.into())
    }
}

impl std::fmt::Display for HookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HookError {}

/// A failure observed by the hooks in the process where it occurred.
#[derive(Debug)]
#[non_exhaustive]
pub struct LaunchError {
    pub reason: FailureReason,
    pub phase: LaunchPhase,
    /// OS error or backend diagnostic for the caller's local stderr only.
    /// Neither the reason-code pipe to the supervisor nor status reports
    /// contain this text. It is never sent to the other launcher process
    /// when bubblewrap is used.
    pub detail: String,
}

/// The reason and the exit code to return from the dedicated launcher.
#[derive(Debug)]
#[non_exhaustive]
pub struct LaunchFailure {
    pub reason: FailureReason,
    pub exit_code: ExitCode,
}

/// A failure observed by the outer supervisor while setting up bubblewrap.
/// Diagnostics from Inner do not travel with this outcome.
#[derive(Debug)]
#[non_exhaustive]
pub struct InnerFailure {
    /// The reported reason code, or the supervisor's inferred reason if no
    /// code was sent (including in [`ReasonDelivery::Caller`] mode).
    pub reason: FailureReason,
    /// The raw child wait status, including a terminating signal, if any.
    pub status: ExitStatus,
    /// Whether Inner reported a reason code or, in [`ReasonDelivery::Caller`]
    /// mode, signaled a setup refusal without sending a code. False if the
    /// child exited before setup completed without reporting a failure.
    pub reported: bool,
}

/// Optional callbacks in the dedicated launcher, not in the target.
/// Hooks are trusted launcher code and must not keep additional descriptors
/// open across exec, start threads, or exec a target themselves.
pub trait LaunchHooks {
    /// Receive status reports in emission order, replacing built-in stderr output.
    fn report(&mut self, _event: &LaunchEvent<'_>) {}

    /// Called only in Outer, after a successful bubblewrap probe and before
    /// collecting the mount snapshot. May prepare files, but cannot edit the plan.
    /// Called once, even if bubblewrap has to be set up a second time because a
    /// file changed before it was mounted.
    /// `run_launcher_with` requires each `denied_when_mounts_apply` path to
    /// exist and already be canonical after this hook. Symlinks and other
    /// noncanonical spellings refuse launch; checks use the declared paths
    /// unchanged. Approved direct fallback reports these assertions as dropped
    /// and does not invoke this hook. The legacy launcher resolves the paths
    /// up front, before probing.
    fn before_bubblewrap(&mut self, _plan: &MountPlan<'_>) -> Result<(), HookError> {
        Ok(())
    }

    /// Select who checks the applicable assertions. Only `run_launcher_with`
    /// allows replacing the library checks; the standalone launcher always checks.
    fn deny_checks(&self) -> DenyChecks {
        DenyChecks::Library
    }

    /// Called after confinement, before target exec and before acknowledging
    /// setup in Inner. With [`DenyChecks::Caller`], this hook must verify every
    /// listed path. An error always refuses the launch, without fallback.
    fn after_apply(&mut self, _checks: &AppliedChecks<'_>) -> Result<(), HookError> {
        Ok(())
    }

    /// Called in the failing process before its reason code is written.
    /// The caller must exit with the returned code, never retry without confinement.
    fn on_failure(&mut self, _error: &LaunchError) -> ExitCode {
        ExitCode::from(crate::SANDBOX_UNAVAILABLE_EXIT_CODE as u8)
    }

    /// Called in Outer when Inner reports a failure or the child exits before
    /// acknowledging setup. If bubblewrap was tried twice, this is called only
    /// for the second try. The default uses the child's own exit code, or 78
    /// if it died by signal and therefore has no exit code.
    fn on_inner_failure(&mut self, failure: &InnerFailure) -> ExitCode {
        let code = failure
            .status
            .code()
            .and_then(|code| u8::try_from(code).ok());
        ExitCode::from(code.unwrap_or(crate::SANDBOX_UNAVAILABLE_EXIT_CODE as u8))
    }
}

pub(super) struct DefaultHooks;

impl LaunchHooks for DefaultHooks {
    fn report(&mut self, event: &LaunchEvent<'_>) {
        match event {
            LaunchEvent::Fallback {
                cause,
                reads,
                dropped,
            } => {
                let mut entries: Vec<_> = dropped.iter().map(String::as_str).collect();
                entries.push(cause.code());
                entries.sort_unstable();
                entries.dedup();
                eprintln!("sandbox-launch: profile={reads} unenforced=[{}] (bubblewrap unavailable; using direct Landlock)", entries.join(","));
            }
            LaunchEvent::MountReport {
                backend,
                profile,
                unenforced,
            } => {
                let backend = if *backend == NativeBackend::BubblewrapLandlock {
                    "bwrap+landlock"
                } else {
                    "bwrap"
                };
                eprintln!(
                    "sandbox-launch: reads={} backend={backend} unenforced=[{}]",
                    profile.reads,
                    unenforced.join(",")
                );
            }
            LaunchEvent::UserOwnedFilesSkipped { skipped } => {
                eprintln!("sandbox-launch: skipped=[{}]", skipped.join(","));
            }
            LaunchEvent::LandlockReport {
                profile,
                unenforced,
                ..
            } if !unenforced.is_empty() => {
                eprintln!(
                    "sandbox-launch: reads={} backend=landlock unenforced=[{}]",
                    profile.reads,
                    unenforced.join(",")
                );
            }
            LaunchEvent::SignalScope { backend, scope } if *backend != NativeBackend::Seatbelt => {
                let scope = if *scope == SignalScope::SameCommand {
                    "same_command"
                } else {
                    "not_enforced"
                };
                eprintln!("sandbox-launch: signal_scope={scope}");
            }
            LaunchEvent::LocalSockets { served } => {
                let sockets = if *served { "served" } else { "closed" };
                eprintln!("sandbox-launch: local_sockets={sockets}");
            }
            LaunchEvent::DeleteRefusals { count, first } => {
                eprintln!("sandbox-launch: delete_refusals={count} first={first:?}");
            }
            _ => {}
        }
    }
}
