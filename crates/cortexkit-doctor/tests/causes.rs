#![cfg(any(unix, windows))]

use std::{collections::BTreeSet, io};

use cortexkit_causes::{Cause, CauseList, ValueType};
use cortexkit_doctor::{causes, store::NotRead, CAUSES_JSON};

#[test]
fn doctor_causes_match_the_published_list_in_both_directions() {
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
        assert!(value.optional);
    }

    let cases = [
        (NotRead::InUse, "not_checked_in_use", "wait"),
        (
            NotRead::NetworkFileSystem,
            "not_checked_network_disk",
            "disk",
        ),
        (NotRead::LogWithoutLease, "not_checked_maybe_in_use", "wait"),
        (NotRead::LogNeedsWrite, "not_checked_needs_start", "other"),
        (
            NotRead::InterruptedWrite,
            "not_checked_needs_start",
            "other",
        ),
        (NotRead::LinkElsewhere, "not_checked_elsewhere", "disk"),
        (
            NotRead::CannotAsk(io::Error::other("could not read /private/fixture/store.db")),
            "not_checked_unreadable",
            "disk",
        ),
    ];
    let mut emitted = BTreeSet::new();
    for (reason, code, group) in cases {
        let finding = reason.finding();
        let expected = Cause::new(code, group).with_module("cortexkit-doctor");
        assert_eq!(finding.causes(), &[expected], "{reason:?}");
        for cause in finding.causes() {
            list.allows(cause).unwrap();
            emitted.insert(cause.code.clone());
        }
    }
    assert_eq!(
        emitted,
        list.causes.into_iter().map(|row| row.code).collect()
    );
}
