//! Causes reported by the doctor's own checks.

#[cfg(any(unix, windows))]
use cortexkit_causes::Cause;
use cortexkit_causes::{StaticCauseDefinition, StaticCauseList, StaticValueSpec};

const MODULE: &[StaticValueSpec] = &[StaticValueSpec::thing("module", "module").optional()];

const fn definition(
    code: &'static str,
    group: &'static str,
    about: &'static str,
) -> StaticCauseDefinition {
    StaticCauseDefinition::new(code, group, about).with_values(MODULE)
}

pub(crate) const NOT_CHECKED_ELSEWHERE: StaticCauseDefinition = definition(
    "not_checked_elsewhere",
    "disk",
    "The check does not follow a store link outside its folder. Use the store in the part's own folder to have it checked.",
);
pub(crate) const NOT_CHECKED_IN_USE: StaticCauseDefinition = definition(
    "not_checked_in_use",
    "wait",
    "The store was used during the check. Run the check when the part is stopped.",
);
pub(crate) const NOT_CHECKED_MAYBE_IN_USE: StaticCauseDefinition = definition(
    "not_checked_maybe_in_use",
    "wait",
    "The store has a log of recent changes but no lock file where the check looks. If the part is running, check again after it stops.",
);
pub(crate) const NOT_CHECKED_NEEDS_START: StaticCauseDefinition = definition(
    "not_checked_needs_start",
    "other",
    "The store needs to be opened for writing before it can be checked. Start the part once, then stop it and check again.",
);
pub(crate) const NOT_CHECKED_NETWORK_DISK: StaticCauseDefinition = definition(
    "not_checked_network_disk",
    "disk",
    "The store is on network storage, where the check cannot tell whether another computer is using it. The check needs the store to be on local storage.",
);
pub(crate) const NOT_CHECKED_UNREADABLE: StaticCauseDefinition = definition(
    "not_checked_unreadable",
    "disk",
    "The system could not tell whether the store is safe to read. If the check still cannot read it when the part is stopped, report it.",
);

/// The doctor's published codes, also available as [`crate::CAUSES_JSON`].
pub static LIST: StaticCauseList = StaticCauseList::new(
    "cortexkit-doctor",
    &[
        NOT_CHECKED_ELSEWHERE,
        NOT_CHECKED_IN_USE,
        NOT_CHECKED_MAYBE_IN_USE,
        NOT_CHECKED_NEEDS_START,
        NOT_CHECKED_NETWORK_DISK,
        NOT_CHECKED_UNREADABLE,
    ],
);

#[cfg(any(unix, windows))]
pub(crate) fn make(definition: StaticCauseDefinition) -> Cause {
    Cause::new(definition.code, definition.group).with_module(LIST.owner)
}
