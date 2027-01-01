//! The folder in which a repair works: who may touch it, and what a crash leaves
//! in it.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

use cortexkit_store::{
    acquire_store_lease, open_sqlite,
    repair::{
        kit::{FIRST_IN_EXCHANGE, STOPS},
        refusal, repair_sqlite, Missing, RepairEnd, RepairRefusal, RepairRules, Settled, TableRule,
    },
    SqliteOpenOptions, StorageDescriptor, StoreError,
};
use rusqlite::Transaction;

use crate::{
    interrupted::{damaged, files, is_damaged, stopped_at},
    sample::{descriptor, fresh, repair, Folder, Rules},
};

fn work(folder: &Folder) -> PathBuf {
    folder.0.join("store/store.db.cortexkit-repair")
}

fn renamed(folder: &Folder) -> StorageDescriptor {
    let mut descriptor = descriptor(&folder.store());
    descriptor.storage_namespace = "other".into();
    descriptor
}

/// Every file below a folder with its content, but not the locks.
fn everything(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(everything(&path));
        } else if path.extension().is_none_or(|end| end != "lease") {
            found.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

const MARKER: &str = r#"{ "format": 1, "database": "store.db", "module_id": "sample",
    "storage_namespace": "default" }"#;

#[test]
fn an_open_removes_nothing_that_only_has_the_right_name() {
    let foreign: &[(&str, &[(&str, &str)])] = &[
        (
            "the names of an earlier design",
            &[
                ("store-repair.db", "a person's rescue"),
                ("store-repair.json", "{}"),
                ("store-repair.db-journal", "x"),
            ],
        ),
        (
            "no marker",
            &[("store.db.cortexkit-repair/new.db", "a person's database")],
        ),
        (
            "a later version",
            &[
                ("store.db.cortexkit-repair/new.db", "x"),
                (
                    "store.db.cortexkit-repair/marker.json",
                    &MARKER.replace(": 1", ": 2"),
                ),
            ],
        ),
        (
            "another database",
            &[
                ("store.db.cortexkit-repair/new.db", "x"),
                (
                    "store.db.cortexkit-repair/marker.json",
                    &MARKER.replace("store.db", "other.db"),
                ),
            ],
        ),
        (
            "another owner",
            &[
                ("store.db.cortexkit-repair/new.db", "x"),
                (
                    "store.db.cortexkit-repair/marker.json",
                    &MARKER.replace("default", "other"),
                ),
            ],
        ),
        (
            "not a folder",
            &[("store.db.cortexkit-repair", "a person's note")],
        ),
        (
            "an unfinished copy of another program",
            &[("damaged-store/20260714T101112Z.partial/store.db", "x")],
        ),
    ];
    for (what, made) in foreign {
        let folder = damaged();
        for (name, content) in *made {
            let path = folder.0.join("store").join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let there = || {
            let mut all = everything(&folder.0.join("store"));
            all.retain(|(path, _)| {
                !matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("store.db-wal" | "store.db-shm")
                ) && *path != folder.store()
            });
            all
        };
        let before = there();
        assert_eq!(before.len(), made.len());
        drop(open_sqlite(&descriptor(&folder.store())).unwrap());
        assert!(there() == before, "{what}: an open has changed it");

        // A repair works beside it or says what is in its way.
        let end = repair(&folder.store());
        if made[0].0.starts_with("store.db.cortexkit-repair") {
            let RepairEnd::NotRepairable(refused) = &end else {
                panic!("{what}: {end:?}");
            };
            assert_eq!(refused.code, refusal::FOLDER_IN_THE_WAY, "{what}");
            assert!(there() == before, "{what}: a repair has changed it");
        } else {
            assert!(matches!(end, RepairEnd::Repaired(_)), "{what}: {end:?}");
            let after = there();
            assert!(before.iter().all(|file| after.contains(file)), "{what}");
        }
    }
}

#[test]
fn a_database_with_the_same_stem_keeps_its_own_repair() {
    let folder = damaged();
    stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
    let before = everything(&folder.0.join("store"));
    let sibling = folder.0.join("store/store.sqlite");
    drop(open_sqlite(&descriptor(&sibling)).unwrap());
    std::fs::remove_file(&sibling).unwrap();
    assert!(everything(&folder.0.join("store")) == before);
    // The kept copies of one aren't the other's.
    assert_eq!(
        cortexkit_store::kept_damaged_copies(&descriptor(&sibling)).unwrap(),
        []
    );
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    assert!(!is_damaged(&folder.store()));
}

#[test]
fn another_owner_leaves_a_cut_repair_alone() {
    for point in STOPS
        .iter()
        .filter(|point| !matches!(**point, "begin: the folder is there"))
    {
        let folder = damaged();
        stopped_at(&folder.store(), point);
        let before = everything(&work(&folder));
        assert!(!before.is_empty(), "{point}");
        let error = open_sqlite(&renamed(&folder)).map(drop).unwrap_err();
        assert!(
            matches!(error, StoreError::OwnershipMismatch { .. }),
            "{point}: {error:?}"
        );
        let end = repair_sqlite(&renamed(&folder), &Rules, &mut |_| {}).unwrap();
        let RepairEnd::NotRepairable(refused) = end else {
            panic!("{point}: {end:?}");
        };
        assert_eq!(refused.code, refusal::FOREIGN_DATABASE, "{point}");
        assert!(everything(&work(&folder)) == before, "{point}");
    }
}

/// Runs something while a repair is at work.
struct Meanwhile<'a>(&'a dyn Fn());

impl RepairRules for Meanwhile<'_> {
    fn tables(&self) -> &[TableRule] {
        Rules.tables()
    }

    fn settle(&self, tx: &Transaction<'_>, missing: &[Missing]) -> Result<Settled, RepairRefusal> {
        (self.0)();
        Rules.settle(tx, missing)
    }
}

#[test]
fn nobody_else_opens_the_file_while_it_is_repaired() {
    let folder = damaged();
    let elsewhere = Folder::new();
    let live = elsewhere.0.join("live/live.db");
    drop(open_sqlite(&descriptor(&live)).unwrap());
    let seen = RefCell::new(Vec::new());
    let look = || {
        let mut seen = seen.borrow_mut();
        let held = |error: StoreError| matches!(error, StoreError::Lease(_));
        seen.push(open_sqlite(&renamed(&folder)).is_err_and(held));
        // The lease of another store, which this file isn't.
        let lease = acquire_store_lease(&descriptor(&live)).unwrap();
        let scratch = lease.open_scratch(folder.store(), SqliteOpenOptions::default());
        seen.push(scratch.is_err_and(held));
        let end = repair_sqlite(&renamed(&folder), &Rules, &mut |_| {}).unwrap();
        seen.push(
            matches!(end, RepairEnd::NotRepairable(refused) if refused.code == refusal::FILES_IN_USE),
        );
    };
    let end = repair_sqlite(&descriptor(&folder.store()), &Meanwhile(&look), &mut |_| {}).unwrap();
    assert!(matches!(end, RepairEnd::Repaired(_)), "{end:?}");
    assert_eq!(*seen.borrow(), [true; 3]);
}

#[test]
fn a_scratch_open_finishes_the_repair_of_its_file_and_stays_out_of_the_folder() {
    let folder = damaged();
    stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
    let elsewhere = Folder::new();
    let live = elsewhere.0.join("live/live.db");
    let lease = acquire_store_lease(&descriptor(&live)).unwrap();
    for name in ["new.db", "copy/store.db", "anything.db"] {
        let path = work(&folder).join(name);
        let error = lease
            .open_scratch(path, SqliteOpenOptions::default())
            .map(drop)
            .unwrap_err();
        assert!(error.to_string().contains("repair"), "{error}");
    }
    #[cfg(unix)]
    {
        let link = folder.0.join("elsewhere");
        std::os::unix::fs::symlink(work(&folder), &link).unwrap();
        let scratch = lease.open_scratch(link.join("new.db"), SqliteOpenOptions::default());
        assert!(scratch.is_err());
    }
    let scratch = lease
        .open_scratch(folder.store(), SqliteOpenOptions::default())
        .unwrap();
    assert!(scratch.finished_repair().unwrap().is_some());
    drop(scratch);
    assert!(!is_damaged(&folder.store()));
}

#[test]
fn what_cant_be_removed_doesnt_keep_the_store_closed() {
    let folder = damaged();
    stopped_at(&folder.store(), "build: the rows are copied");
    let stuck = work(&folder).join("new.db-shm");
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("x"), "x").unwrap();
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    assert!(work(&folder).exists());
    std::fs::remove_dir_all(stuck).unwrap();
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    assert_eq!(files(&folder), ["store.db"]);
}

#[test]
fn a_repair_uses_a_folder_whose_marker_was_cut() {
    for content in ["", "{\n  \"about\": \"cortexkit-store rep", "\0\0\0\0"] {
        let folder = damaged();
        stopped_at(&folder.store(), "begin: the folder is there");
        std::fs::write(work(&folder).join("marker.json.partial"), content).unwrap();
        drop(open_sqlite(&descriptor(&folder.store())).unwrap());
        let end = repair(&folder.store());
        assert!(matches!(end, RepairEnd::Repaired(_)), "{end:?}");
        assert_eq!(files(&folder), ["damaged-store", "store.db"]);
    }
    let folder = damaged();
    std::fs::create_dir(work(&folder)).unwrap();
    std::fs::write(work(&folder).join("marker.json.partial"), "mine").unwrap();
    assert!(matches!(
        repair(&folder.store()),
        RepairEnd::NotRepairable(_)
    ));
}

#[test]
fn a_restored_main_file_beside_the_old_log_isnt_replaced() {
    let folder = damaged();
    stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
    // Somebody puts a backup in the damaged file's place and forgets the log.
    let backup = fresh();
    let conn = rusqlite::Connection::open(backup.store()).unwrap();
    conn.execute("UPDATE sent SET target = 'of the backup'", [])
        .unwrap();
    drop(conn);
    std::fs::copy(backup.store(), folder.store()).unwrap();
    let store = open_sqlite(&descriptor(&folder.store())).unwrap();
    let found: i64 = store
        .with_conn(|conn| {
            conn.query_row(
                "SELECT count(*) FROM sent WHERE target = 'of the backup'",
                [],
                |row| row.get(0),
            )
        })
        .unwrap();
    assert!(found > 0, "the repair has replaced the backup");
}

/// The crate refuses a link when it protects the file, after SQLite has made the
/// database. The look for a repair must not end the open before that.
#[cfg(unix)]
#[test]
fn a_link_that_leads_nowhere_yet_is_followed() {
    let folder = Folder::new();
    std::fs::create_dir(folder.0.join("real")).unwrap();
    std::fs::create_dir(folder.0.join("store")).unwrap();
    std::os::unix::fs::symlink("../real/data.db", folder.store()).unwrap();
    let error = open_sqlite(&descriptor(&folder.store()))
        .map(drop)
        .unwrap_err();
    assert!(matches!(error, StoreError::Backend(_)), "{error:?}");
    assert!(folder.0.join("real/data.db").exists());
}
