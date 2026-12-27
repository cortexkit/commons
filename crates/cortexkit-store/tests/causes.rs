use std::{collections::BTreeSet, io};

use cortexkit_causes::{Cause, CauseList, Value, ValueType};
use cortexkit_lease::LeaseKey;
use cortexkit_store::{causes, LeaseError, StoreError, CAUSES_JSON};

const MODULE: &str = "example-part";
const DETAIL: &str = "could not read /private/fixture/store.db";

fn assert_cause(cause: &Cause, code: &str, group: &str, list: &CauseList) {
    assert_eq!(
        *cause,
        Cause::new(code, group)
            .with_module("cortexkit-store")
            .with_value("module", Value::thing(MODULE)),
    );
    cause.check().unwrap();
    list.allows(cause).unwrap();
}

#[test]
fn store_causes_match_the_published_list_in_both_directions() {
    let list = causes::LIST.to_list();
    assert_eq!(list.to_json(), CAUSES_JSON);
    assert_eq!(CauseList::parse(CAUSES_JSON).unwrap(), list);
    for row in &list.causes {
        let [value] = row.values.as_slice() else {
            panic!("{} must declare exactly one value", row.code);
        };
        assert_eq!(value.name, "module");
        assert_eq!(value.value_type, ValueType::Thing);
        assert_eq!(value.of.as_ref().unwrap().as_str(), "module");
        assert!(!value.optional);
    }

    use StoreError::*;
    let cases = [
        (Damaged(DETAIL.into()), "database_damaged", "disk"),
        (
            Lease(LeaseError::Held {
                key: LeaseKey::new("holder", "sqlite", DETAIL),
            }),
            "database_in_use",
            "wait",
        ),
        (
            Fenced {
                holder_epoch: 1,
                db_epoch: 2,
            },
            "database_in_use",
            "wait",
        ),
        (
            OwnershipMismatch {
                recorded_module_id: "old-part".into(),
                recorded_storage_namespace: DETAIL.into(),
                requested_module_id: MODULE.into(),
                requested_storage_namespace: DETAIL.into(),
            },
            "database_foreign",
            "defect",
        ),
        (
            RemovalsOwnerMismatch {
                journal_module_id: "old-part".into(),
                journal_storage_namespace: DETAIL.into(),
                expected_module_id: MODULE.into(),
                expected_storage_namespace: DETAIL.into(),
            },
            "database_foreign",
            "defect",
        ),
        (StorageFull(DETAIL.into()), "disk_full", "disk"),
        (
            Io(io::Error::new(io::ErrorKind::StorageFull, DETAIL)),
            "disk_full",
            "disk",
        ),
        (
            Io(io::Error::new(io::ErrorKind::QuotaExceeded, DETAIL)),
            "disk_full",
            "disk",
        ),
        (
            Lease(LeaseError::Io(io::Error::new(
                io::ErrorKind::StorageFull,
                DETAIL,
            ))),
            "disk_full",
            "disk",
        ),
        (
            RemovalsUnreadable {
                detail: DETAIL.into(),
            },
            "deletions_unreadable",
            "disk",
        ),
        (
            RemovalsBehindStore {
                journal_seq: 2,
                store_seq: 3,
            },
            "deletions_unreadable",
            "disk",
        ),
        (
            RemovalsMissing { store_seq: 3 },
            "deletions_unreadable",
            "disk",
        ),
        (Backend("disk full".into()), "database_unavailable", "disk"),
        (
            Io(io::Error::other("disk full")),
            "database_unavailable",
            "disk",
        ),
        (
            Lease(LeaseError::Io(io::Error::other("database is locked"))),
            "database_unavailable",
            "disk",
        ),
        (
            SchemaVersionsUnavailable {
                reason: DETAIL.into(),
            },
            "database_unavailable",
            "disk",
        ),
        (Migration(DETAIL.into()), "database_unavailable", "disk"),
        (
            UnsupportedBackend("other".into()),
            "database_internal",
            "defect",
        ),
        (RemovalsHandlerRequired, "database_internal", "defect"),
    ];
    let mut emitted = BTreeSet::new();
    for (error, code, group) in cases {
        let cause = error.cause(MODULE);
        assert_cause(&cause, code, group, &list);
        emitted.insert(cause.code);
    }
    let newer = causes::database_newer(MODULE);
    assert_cause(&newer, "database_newer", "update", &list);
    emitted.insert(newer.code);
    assert_eq!(
        emitted,
        list.causes.into_iter().map(|row| row.code).collect()
    );
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_causes_use_primary_codes_not_messages() {
    use cortexkit_store::sqlite_error_cause;
    use rusqlite::{ffi, Error};

    let list = causes::LIST.to_list();
    for (raw, code, group) in [
        (ffi::SQLITE_CORRUPT, "database_damaged", "disk"),
        (ffi::SQLITE_CORRUPT_INDEX, "database_damaged", "disk"),
        (ffi::SQLITE_NOTADB, "database_damaged", "disk"),
        (ffi::SQLITE_BUSY, "database_in_use", "wait"),
        (ffi::SQLITE_BUSY_SNAPSHOT, "database_in_use", "wait"),
        (ffi::SQLITE_LOCKED, "database_in_use", "wait"),
        (ffi::SQLITE_LOCKED_SHAREDCACHE, "database_in_use", "wait"),
        (ffi::SQLITE_FULL, "disk_full", "disk"),
        (ffi::SQLITE_IOERR, "database_unavailable", "disk"),
    ] {
        let error = Error::SqliteFailure(ffi::Error::new(raw), Some("disk full".into()));
        assert_cause(&sqlite_error_cause(&error, MODULE), code, group, &list);
    }
    assert_cause(
        &sqlite_error_cause(&Error::QueryReturnedNoRows, MODULE),
        "database_unavailable",
        "disk",
        &list,
    );
}
