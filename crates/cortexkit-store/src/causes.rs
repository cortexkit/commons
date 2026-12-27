//! Causes reported by the store, shared by every caller that uses it.

use cortexkit_causes::{Cause, StaticCauseDefinition, StaticCauseList, StaticValueSpec, Value};

const MODULE: &[StaticValueSpec] = &[StaticValueSpec::thing("module", "module")];

const fn definition(
    code: &'static str,
    group: &'static str,
    about: &'static str,
) -> StaticCauseDefinition {
    StaticCauseDefinition::new(code, group, about).with_values(MODULE)
}

pub(crate) const DATABASE_DAMAGED: StaticCauseDefinition = definition(
    "database_damaged",
    "disk",
    "The database of a part is damaged. Bringing the part back from a backup repairs it; without a backup its data is lost.",
);
pub(crate) const DATABASE_FOREIGN: StaticCauseDefinition = definition(
    "database_foreign",
    "defect",
    "The database or its deletion records belong to a different part or store. Restore the backup that belongs to this store.",
);
pub(crate) const DATABASE_IN_USE: StaticCauseDefinition = definition(
    "database_in_use",
    "wait",
    "Another process is using the database or has taken it over. Wait for it to finish or use the part that is already running.",
);
pub(crate) const DATABASE_INTERNAL: StaticCauseDefinition = definition(
    "database_internal",
    "defect",
    "This build cannot open the database as configured. Report the problem to the maintainers.",
);
const DATABASE_NEWER: StaticCauseDefinition = definition(
    "database_newer",
    "update",
    "The database was written by a newer version of the part. Use a version of the part that can read it.",
);
pub(crate) const DATABASE_UNAVAILABLE: StaticCauseDefinition = definition(
    "database_unavailable",
    "disk",
    "The part could not access its database or finish preparing it. If the storage is available and the problem persists, report it.",
);
pub(crate) const DELETIONS_UNREADABLE: StaticCauseDefinition = definition(
    "deletions_unreadable",
    "disk",
    "The part cannot read all of its deletion records and will not serve data that may have been deleted. Restore the newest deletion records for this store from backup.",
);
pub(crate) const DISK_FULL: StaticCauseDefinition = definition(
    "disk_full",
    "disk",
    "The database cannot be written because its storage is full. Free up space on that storage.",
);

/// The store's published codes, also available as [`crate::CAUSES_JSON`].
pub static LIST: StaticCauseList = StaticCauseList::new(
    "cortexkit-store",
    &[
        DATABASE_DAMAGED,
        DATABASE_FOREIGN,
        DATABASE_IN_USE,
        DATABASE_INTERNAL,
        DATABASE_NEWER,
        DATABASE_UNAVAILABLE,
        DELETIONS_UNREADABLE,
        DISK_FULL,
    ],
);

pub(crate) fn make(definition: StaticCauseDefinition, module_id: &str) -> Cause {
    Cause::new(definition.code, definition.group)
        .with_module(LIST.owner)
        .with_value("module", Value::thing(module_id))
}

/// The cause to send when the caller finds that its database is newer than it understands.
pub fn database_newer(module_id: &str) -> Cause {
    make(DATABASE_NEWER, module_id)
}
