//! Native sandbox profiles and the final launch step for a dedicated process.

pub mod profile;
pub use profile::{
    LandlockFallback, LinuxMountPolicy, NetworkPolicy, ReadPolicy, ReadableNames,
    SandboxDataPolicy, SandboxProfile, SandboxProfileError, SocketScope, SANDBOX_PROFILE_VERSION,
};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod launch;
#[cfg(target_os = "linux")]
pub use launch::landlock_backend as landlock;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use launch::run_launcher;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod probe;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use probe::probe;

pub const SANDBOX_UNAVAILABLE_EXIT_CODE: i32 = 78;

/// A machine-readable reason sent over the launcher's failure pipe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FailureReason {
    BubblewrapMissing,
    UserNamespacesBlocked,
    LandlockUnavailable,
    ProfileInvalid,
    ProfileVersionMismatch,
    RuleRejected,
    DenyCheckFailed,
    /// Confinement applied, but the OS could not execute the target program.
    TargetExecFailed,
    NetworkOffUnenforceable,
    WindowsRunsAsYou,
}

impl FailureReason {
    pub const fn code(self) -> &'static str {
        match self {
            Self::BubblewrapMissing => "bubblewrap_missing",
            Self::UserNamespacesBlocked => "user_namespaces_blocked",
            Self::LandlockUnavailable => "landlock_unavailable",
            Self::ProfileInvalid => "profile_invalid",
            Self::ProfileVersionMismatch => "profile_version_mismatch",
            Self::RuleRejected => "rule_rejected",
            Self::DenyCheckFailed => "deny_check_failed",
            Self::TargetExecFailed => "target_exec_failed",
            Self::NetworkOffUnenforceable => "network_off_unenforceable",
            Self::WindowsRunsAsYou => "windows_runs_as_you",
        }
    }
}

impl std::fmt::Display for FailureReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for FailureReason {}

/// Sandbox availability with either network setting.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Availability {
    pub network_on: Result<(), FailureReason>,
    pub network_off: Result<(), FailureReason>,
}

/// Windows does not have a supported confinement backend.
#[cfg(windows)]
pub fn probe(_launcher: &std::path::Path) -> Availability {
    Availability {
        network_on: Err(FailureReason::WindowsRunsAsYou),
        network_off: Err(FailureReason::WindowsRunsAsYou),
    }
}

#[cfg(all(test, windows))]
#[test]
fn windows_probe_refuses_both_network_choices() {
    let availability = probe(std::path::Path::new("unused"));
    assert_eq!(
        availability.network_on,
        Err(FailureReason::WindowsRunsAsYou)
    );
    assert_eq!(
        availability.network_off,
        Err(FailureReason::WindowsRunsAsYou)
    );
}
