use std::collections::{BTreeMap, BTreeSet};

use cortexkit_causes::{CauseList, Value, ValueType};
use cortexkit_restore::answer::codes::{NO_ROOM, SHARED_REFUSAL_CODES, UNDELIVERED};
use cortexkit_restore::causes::{refusal_cause, CAUSE_LIST_JSON};

#[test]
fn packaged_causes_are_exactly_the_shared_refusals() {
    let list = CauseList::parse(CAUSE_LIST_JSON).unwrap();
    assert_eq!(list.owner, "cortexkit-restore");
    let published: BTreeSet<_> = list
        .causes
        .iter()
        .map(|cause| cause.code.as_str())
        .collect();
    assert_eq!(published, SHARED_REFUSAL_CODES.iter().copied().collect());
    for definition in &list.causes {
        let cause = refusal_cause(&definition.code, BTreeMap::new()).unwrap();
        assert_eq!(cause.code, definition.code);
        assert_eq!(cause.group, definition.group);
        assert_eq!(cause.module.as_deref(), Some("cortexkit-restore"));
        assert!(cause.started.is_none());
        assert!(cause.values.is_empty());
        if definition.code == NO_ROOM {
            let values: BTreeSet<_> = definition.values.iter().map(|v| v.name.as_str()).collect();
            assert_eq!(values, BTreeSet::from(["free_bytes", "needs_bytes"]));
            assert!(definition
                .values
                .iter()
                .all(|v| v.value_type == ValueType::Size && v.optional));
        } else if definition.code == UNDELIVERED {
            let values: Vec<_> = definition.values.iter().map(|v| v.name.as_str()).collect();
            assert_eq!(values, ["module", "to_computer"]);
            assert!(definition.values.iter().all(|v| v.optional));
        } else {
            assert!(definition.values.is_empty());
        }
    }
}

#[test]
fn shared_refusal_cause_refuses_unknown_codes_wrong_types_and_undeclared_values() {
    let sizes = BTreeMap::from([
        ("needs_bytes".into(), Value::size(4096)),
        ("free_bytes".into(), Value::size(256)),
    ]);
    let cause = refusal_cause(NO_ROOM, sizes.clone()).unwrap();
    assert_eq!(cause.values, sizes);
    assert!(CauseList::parse(CAUSE_LIST_JSON)
        .unwrap()
        .allows(&cause)
        .is_ok());
    assert!(refusal_cause("example_local_rule", BTreeMap::new()).is_err());
    assert!(refusal_cause("restore_not_confirmed", BTreeMap::new()).is_err());
    assert!(refusal_cause("run_unknown", sizes).is_err());
    assert!(refusal_cause(
        NO_ROOM,
        BTreeMap::from([("needs_bytes".into(), Value::name("many"))])
    )
    .is_err());
    assert!(refusal_cause(NO_ROOM, BTreeMap::from([("extra".into(), Value::count(1))])).is_err());
}
