//! The copies of damaged files.

use std::time::{Duration, SystemTime};

use cortexkit_store::{
    delete_damaged_copy, delete_expired_damaged_copies, kept_damaged_copies,
    repair::{
        kit::{Damager, PageUse},
        RepairEnd,
    },
    StorageBackend,
};

use crate::sample::{descriptor, fresh, repair};

#[test]
fn copies_are_listed_deleted_by_name_and_expire_after_thirty_days() {
    let folder = fresh();
    let descriptor = descriptor(&folder.store());
    for seed in 0..3 {
        let mut damager = Damager::new(&folder.store(), seed).unwrap();
        let page = damager.any_page_of("tasks_by_chat", PageUse::Leaf).unwrap();
        damager.zeros(page).unwrap();
        let RepairEnd::Repaired(report) = repair(&folder.store()) else {
            panic!("an index can be made again");
        };
        assert!(kept_damaged_copies(&descriptor)
            .unwrap()
            .contains(&report.kept));
    }
    let kept = folder.0.join("store/damaged-store");
    // What isn't a kept copy is neither listed nor deleted.
    std::fs::create_dir(kept.join("somebody-elses")).unwrap();
    let copies = kept_damaged_copies(&descriptor).unwrap();
    assert_eq!(copies.len(), 3);
    assert!(copies.iter().all(|copy| copy.bytes > 1 << 20));

    for name in [
        "",
        "..",
        ".",
        "somebody-elses",
        "../../store",
        "20200101T000000Z",
    ] {
        assert!(!delete_damaged_copy(&descriptor, name).unwrap(), "{name:?}");
    }
    assert!(delete_damaged_copy(&descriptor, &copies[0].name).unwrap());
    assert!(!delete_damaged_copy(&descriptor, &copies[0].name).unwrap());
    assert_eq!(kept_damaged_copies(&descriptor).unwrap(), copies[1..]);

    let day = Duration::from_secs(24 * 60 * 60);
    let now = SystemTime::now();
    assert_eq!(
        delete_expired_damaged_copies(&descriptor, now + 29 * day).unwrap(),
        0
    );
    assert_eq!(
        delete_expired_damaged_copies(&descriptor, now + 31 * day).unwrap(),
        2
    );
    assert_eq!(kept_damaged_copies(&descriptor).unwrap(), []);
    assert!(kept.join("somebody-elses").exists());
}

#[test]
fn a_store_in_memory_has_no_copies() {
    let mut memory = descriptor(std::path::Path::new("x"));
    memory.backend = StorageBackend::Sqlite {
        path: ":memory:".into(),
    };
    assert_eq!(kept_damaged_copies(&memory).unwrap(), []);
    assert!(!delete_damaged_copy(&memory, "20200101T000000Z").unwrap());
    assert_eq!(
        delete_expired_damaged_copies(&memory, SystemTime::now()).unwrap(),
        0
    );
}
