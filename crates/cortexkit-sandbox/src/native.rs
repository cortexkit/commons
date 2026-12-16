use crate::FailureReason;

/// Native confinement mechanisms. With bubblewrap, Landlock is also applied
/// inside the mount namespace; `BubblewrapLandlock` indicates that it adds a
/// filesystem allow-list rather than leaving path policy to the mount layer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum NativeBackend {
    Seatbelt,
    Bubblewrap,
    BubblewrapLandlock,
    Landlock,
}

/// Signal isolation, when requested by the profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SignalScope {
    NotEnforced,
    SameCommand,
}

/// Native support for a network-inheriting launch, independent of any profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct NativeSupport {
    /// Preferred backend if a mount policy and direct fallback are permitted.
    pub backend: Result<NativeBackend, FailureReason>,
    pub effective_landlock_abi: Option<u32>,
    pub required_landlock_abi: Option<u32>,
    pub signal_scope: SignalScope,
}

/// Probe native support without launching a caller target or restricting the
/// calling process. On Linux this may start a short-lived bubblewrap child
/// running `/usr/bin/true` to test namespaces, and queries Landlock's ABI.
/// A particular profile can still fail to apply; use [`crate::probe`] for an
/// end-to-end availability check on supported platforms.
pub fn probe_native() -> NativeSupport {
    #[cfg(target_os = "linux")]
    {
        crate::launch::probe_native()
    }
    #[cfg(not(target_os = "linux"))]
    NativeSupport {
        backend: if cfg!(target_os = "macos") {
            Ok(NativeBackend::Seatbelt)
        } else if cfg!(windows) {
            Err(FailureReason::WindowsRunsAsYou)
        } else {
            Err(FailureReason::RuleRejected)
        },
        effective_landlock_abi: None,
        required_landlock_abi: None,
        signal_scope: if cfg!(target_os = "macos") {
            SignalScope::SameCommand
        } else {
            SignalScope::NotEnforced
        },
    }
}
