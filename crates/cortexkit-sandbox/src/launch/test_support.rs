use super::{bubblewrap, landlock_backend};
use crate::{FailureReason, SandboxProfile};
use std::path::Path;

pub use super::bubblewrap::{plan_bubblewrap, DescriptorRole, Reentry};
#[cfg(feature = "test-support")]
pub use super::bubblewrap::{BubblewrapPlan, DescriptorArg};
pub use super::landlock_backend::LandlockTrace;
pub use crate::profile::read_split::{ListedReadChild, ReadDirectoryLister};
pub use landlock::{AccessFs, BitFlags, Scope};

/// Select the same policy transform used by a native launch.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum LandlockPath<'a> {
    BubblewrapInner { executable: &'a Path },
    DirectFallback { cause: FailureReason },
    Direct,
}

/// Assemble Landlock rules for a canonical profile without applying a ruleset.
/// Direct Landlock builds deny-list read grants by enumerating siblings of
/// denied paths. `inventory` supplies those entries instead of listing host
/// directories. Referenced paths still
/// use real filesystem opens and file/directory masking; use fixture files.
/// The scope in the trace is the requested scope, not the host's effective scope.
pub fn trace_landlock(
    profile: &SandboxProfile,
    path: LandlockPath<'_>,
    inventory: &mut impl ReadDirectoryLister,
) -> Result<LandlockTrace, String> {
    match path {
        LandlockPath::BubblewrapInner { executable } => {
            let profile = bubblewrap::trace_inner_profile(profile, executable)?;
            landlock_backend::trace_inner(&profile).map_err(|error| error.to_string())
        }
        LandlockPath::DirectFallback { cause } => {
            bubblewrap::trace_fallback(profile, cause, inventory)
        }
        LandlockPath::Direct => landlock_backend::trace_direct(profile, &[], inventory)
            .map_err(|error| error.to_string()),
    }
}
