#![cfg(any(unix, windows))]

use cortexkit_causes::CauseList;
use cortexkit_doctor::{store::NotRead, CAUSES_JSON};

#[test]
fn kit_reads_the_doctor_published_causes() {
    let list = CauseList::parse(CAUSES_JSON).unwrap();
    assert_eq!(list.owner, "cortexkit-doctor");
    let finding = NotRead::InUse.finding();
    let [cause] = finding.causes() else {
        panic!("the doctor finding must have one cause");
    };
    list.allows(cause).unwrap();
}
