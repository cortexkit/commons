//! The end of an exchange that didn't go well: the disk doesn't confirm it, the
//! database is gone, the kept copy has changed, or a person has put a backup in
//! the place of the repaired database.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use cortexkit_store::{
    acquire_store_lease, delete_damaged_copy, delete_expired_damaged_copies, kept_damaged_copies,
    open_sqlite,
    repair::{
        kit::{
            leave_wal, with_full_disk_at, with_no_answer_about, Contents, FAILS_IN_PLACE,
            FIRST_IN_EXCHANGE, IN_PLACE,
        },
        repair_sqlite, RepairEnd,
    },
    SqliteStore, StoreError,
};
use rusqlite::Connection;

use crate::{
    interrupted::{damaged, files, is_damaged, stopped_at},
    sample::{descriptor, fresh, Folder, Rules},
};

/// The first point at which the copy of the damaged files is listed.
pub const KEPT: &str = "exchange: the copy is kept";

pub fn work(folder: &Folder, file: &str) -> PathBuf {
    folder.0.join("store/store.db.cortexkit-repair").join(file)
}

fn open(folder: &Folder) -> Result<SqliteStore, StoreError> {
    open_sqlite(&descriptor(&folder.store()))
}

/// The repair of the damaged database, whose report nobody has acknowledged.
pub fn repaired() -> Folder {
    let folder = damaged();
    let end = repair_sqlite(&descriptor(&folder.store()), &Rules, &mut |_| {}).unwrap();
    assert!(matches!(end, RepairEnd::Repaired(_)), "{end:?}");
    folder
}

#[test]
fn an_exchange_that_the_disk_doesnt_confirm_isnt_finished() {
    for point in FAILS_IN_PLACE {
        let folder = damaged();
        let descriptor = descriptor(&folder.store());
        let old = std::fs::File::open(folder.store()).unwrap();
        let end = with_full_disk_at(point, || repair_sqlite(&descriptor, &Rules, &mut |_| {}));
        assert!(matches!(end, Err(StoreError::Io(_))), "{point}: {end:?}");
        assert!(!is_damaged(&folder.store()));
        if point == &FAILS_IN_PLACE[0] {
            // A power cut can give the old file its name back.
            let mut begin = [0; 16];
            use std::io::Read;
            (&old).read_exact(&mut begin).unwrap();
            assert_eq!(&begin, b"SQLite format 3\0", "{point}");
        }
        for _ in 0..2 {
            assert!(work(&folder, "exchange.json").exists(), "{point}");
            assert!(!work(&folder, "finished.json").exists(), "{point}");
            let error = with_full_disk_at(point, || open(&folder).map(drop)).unwrap_err();
            assert!(matches!(error, StoreError::Io(_)), "{point}: {error:?}");
        }
        let store = open(&folder).unwrap();
        assert!(store.finished_repair().unwrap().is_some(), "{point}");
        assert!(!work(&folder, "exchange.json").exists());
    }
}

/// A file system without an atomic rename can lose both names in a power cut.
#[test]
fn a_missing_database_isnt_a_finished_exchange() {
    for spoil in [
        (|path| std::fs::remove_file(path).unwrap()) as fn(PathBuf),
        |path| std::fs::write(path, "").unwrap(),
        |path| std::fs::write(path, [7; 8192]).unwrap(),
    ] {
        for point in [IN_PLACE, "exchange: the -wal is gone"] {
            let folder = damaged();
            stopped_at(&folder.store(), point);
            let _ = std::fs::remove_file(work(&folder, "new.db"));
            spoil(folder.store());
            let before = files(&folder);
            let kept = kept_damaged_copies(&descriptor(&folder.store())).unwrap();
            let error = open(&folder).map(drop).unwrap_err();
            assert!(error.is_damaged(), "{point}: {error:?}");
            assert!(error.to_string().contains(&kept[0].name), "{error}");
            assert_eq!(files(&folder), before, "{point}");
            assert!(work(&folder, "exchange.json").exists(), "{point}");
        }
    }
}

#[test]
fn a_question_without_an_answer_neither_ends_nor_finishes_a_repair() {
    for asked in ["store.db", "exchange.json", "finished.json", "new.db"] {
        for point in [FIRST_IN_EXCHANGE, IN_PLACE] {
            let folder = damaged();
            stopped_at(&folder.store(), point);
            let path = match asked {
                "store.db" => folder.store(),
                name => work(&folder, name),
            };
            let result = with_no_answer_about(&path, || open(&folder).map(drop));
            let error = result.unwrap_err();
            assert!(matches!(error, StoreError::Io(_)), "{point}: {error:?}");
            assert!(work(&folder, "exchange.json").exists(), "{asked}, {point}");
            let store = open(&folder).unwrap();
            assert!(store.finished_repair().unwrap().is_some());
        }
    }
    // Nor does a note that says nothing once the new database is gone.
    let folder = damaged();
    stopped_at(&folder.store(), IN_PLACE);
    std::fs::write(work(&folder, "exchange.json"), "{").unwrap();
    let error = open(&folder).map(drop).unwrap_err();
    assert!(matches!(error, StoreError::Io(_)), "{error:?}");
    assert!(work(&folder, "report.json").exists());
}

#[test]
fn a_changed_kept_copy_ends_a_cut_repair() {
    for (file, content) in [
        ("store.db", Some(&b"cut"[..])),
        ("store.db-wal", Some(&b"cut"[..])),
        ("store.db-wal", None),
    ] {
        let folder = damaged();
        let descriptor = descriptor(&folder.store());
        stopped_at(&folder.store(), KEPT);
        let kept = kept_damaged_copies(&descriptor).unwrap();
        let file = folder
            .0
            .join("store/damaged-store")
            .join(&kept[0].name)
            .join(file);
        match content {
            Some(content) => std::fs::write(&file, content).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
        let store = open(&folder).unwrap();
        assert_eq!(store.finished_repair().unwrap(), None);
        drop(store);
        assert!(is_damaged(&folder.store()), "{file:?}");
    }
}

#[test]
fn a_copy_that_a_cut_repair_needs_cant_be_deleted() {
    let folder = damaged();
    let descriptor = descriptor(&folder.store());
    stopped_at(&folder.store(), KEPT);
    let kept = kept_damaged_copies(&descriptor).unwrap();
    assert!(delete_damaged_copy(&descriptor, &kept[0].name).is_err());
    let later = SystemTime::now() + Duration::from_secs(90 * 24 * 60 * 60);
    assert_eq!(
        delete_expired_damaged_copies(&descriptor, later).unwrap(),
        0
    );
    assert_eq!(kept_damaged_copies(&descriptor).unwrap(), kept);
    drop(open(&folder).unwrap());
    assert!(delete_damaged_copy(&descriptor, &kept[0].name).unwrap());
}

#[test]
fn the_report_isnt_told_for_a_backup() {
    for point in [None, Some(IN_PLACE)] {
        let folder = match point {
            None => repaired(),
            Some(point) => {
                let folder = damaged();
                stopped_at(&folder.store(), point);
                folder
            }
        };
        std::fs::copy(fresh().store(), folder.store()).unwrap();
        let store = open(&folder).unwrap();
        assert_eq!(store.finished_repair().unwrap(), None, "{point:?}");
        drop(store);
        assert_eq!(files(&folder), ["damaged-store", "store.db"]);
    }
    // A backup that is damaged, too, is repaired for itself.
    let folder = repaired();
    let backup = damaged();
    drop(Connection::open(backup.store()).unwrap());
    let healthy = fresh();
    std::fs::copy(healthy.store(), folder.store()).unwrap();
    let end = repair_sqlite(&descriptor(&folder.store()), &Rules, &mut |_| {}).unwrap();
    assert_eq!(end, RepairEnd::NotDamaged);
}

#[test]
fn the_report_stays_with_the_repaired_database() {
    let folder = repaired();
    let conn = Connection::open(folder.store()).unwrap();
    conn.execute_batch(
        "INSERT INTO sent VALUES (900013, 'later', 1); VACUUM; PRAGMA user_version = 99;",
    )
    .unwrap();
    drop(conn);
    let report = open(&folder).unwrap().finished_repair().unwrap();
    assert!(report.is_some());
    let again = repair_sqlite(&descriptor(&folder.store()), &Rules, &mut |_| {}).unwrap();
    assert_eq!(again, RepairEnd::Repaired(report.unwrap()));

    // The same when the process ended before the note was finished.
    let folder = damaged();
    stopped_at(&folder.store(), IN_PLACE);
    let conn = Connection::open(folder.store()).unwrap();
    conn.execute_batch("INSERT INTO sent VALUES (900013, 'later', 1)")
        .unwrap();
    drop(conn);
    assert!(open(&folder).unwrap().finished_repair().unwrap().is_some());
}

/// Every repair gives the database a new mark.
#[test]
fn a_second_repair_has_a_mark_of_its_own() {
    let mark = |folder: &Folder| -> String {
        Connection::open(folder.store())
            .unwrap()
            .query_row("SELECT mark FROM cortexkit_repair", [], |row| row.get(0))
            .unwrap()
    };
    let folder = repaired();
    let first = mark(&folder);
    let store = open(&folder).unwrap();
    let report = store.finished_repair().unwrap().unwrap();
    drop(store);
    let descriptor = descriptor(&folder.store());
    cortexkit_store::repair::acknowledge_repair(&descriptor, &report.kept.name).unwrap();
    let before = Contents::read(&folder.store()).unwrap();
    let mut damager = cortexkit_store::repair::kit::Damager::new(&folder.store(), 5).unwrap();
    // The table with the mark can be damaged like every other.
    let usage = cortexkit_store::repair::kit::PageUse::Leaf;
    let page = damager.any_page_of("cortexkit_repair", usage).unwrap();
    damager.zeros(page).unwrap();
    let end = repair_sqlite(&descriptor, &Rules, &mut |_| {}).unwrap();
    let RepairEnd::Repaired(report) = end else {
        panic!("{end:?}");
    };
    assert_eq!((report.missing, report.emptied), (vec![], vec![]));
    assert_ne!(mark(&folder), first);
    assert!(Contents::read(&folder.store()).unwrap() == before);
}

/// A copy of a repair that has changed nothing holds what the database holds, and
/// what a person deletes from that later. Every further repair would add one.
#[test]
fn a_dropped_exchange_leaves_no_copy_unless_somebody_has_written() {
    type Spoil = fn(&Folder);
    let new_is_damaged: Spoil = |folder| {
        std::fs::write(work(folder, "new.db"), "not the new one").unwrap();
    };
    let new_is_gone: Spoil = |folder| std::fs::remove_file(work(folder, "new.db")).unwrap();
    let copy_is_cut: Spoil = |folder| {
        let kept = kept_damaged_copies(&descriptor(&folder.store())).unwrap();
        let copy = folder.0.join("store/damaged-store").join(&kept[0].name);
        std::fs::write(copy.join("store.db"), "cut").unwrap();
    };
    for point in [KEPT, "exchange: the -wal is gone"] {
        for spoil in [new_is_damaged, new_is_gone, copy_is_cut] {
            for has_written in [false, true] {
                let folder = damaged();
                let descriptor = descriptor(&folder.store());
                stopped_at(&folder.store(), point);
                spoil(&folder);
                if has_written {
                    leave_wal(&folder.store(), |conn| {
                        conn.execute("INSERT INTO sent VALUES (900021, 'later', 1)", [])
                            .map(drop)
                    })
                    .unwrap();
                }
                let store = open(&folder).unwrap();
                assert_eq!(store.finished_repair().unwrap(), None);
                drop(store);
                let kept = kept_damaged_copies(&descriptor).unwrap();
                assert_eq!(kept.len(), usize::from(has_written), "{point}");
                assert!(is_damaged(&folder.store()));
                assert!(!work(&folder, "marker.json").exists());
            }
        }
    }
    // The disk is full, so the copy is in the way more than ever.
    let folder = damaged();
    stopped_at(&folder.store(), KEPT);
    let full = "exchange: the -wal goes into the database";
    drop(with_full_disk_at(full, || open(&folder)).unwrap());
    assert_eq!(files(&folder), ["store.db"]);
}

/// The content of a file, or `None` when there is none.
fn content(folder: &Folder, file: &str) -> Option<Vec<u8>> {
    std::fs::read(folder.0.join("store").join(file)).ok()
}

fn give_up(folder: &Folder) -> Result<bool, StoreError> {
    acquire_store_lease(&descriptor(&folder.store()))
        .unwrap()
        .give_up_cut_repair()
}

const LIVE: [&str; 2] = ["store.db", "store.db-wal"];

#[test]
fn a_repair_that_cant_be_finished_can_be_given_up() {
    for point in FAILS_IN_PLACE {
        let folder = damaged();
        let descriptor = descriptor(&folder.store());
        stopped_at(&folder.store(), KEPT);
        for _ in 0..2 {
            let error = with_full_disk_at(point, || open(&folder).map(drop)).unwrap_err();
            assert!(matches!(error, StoreError::Io(_)), "{point}: {error:?}");
            assert!(error.to_string().contains("give_up_cut_repair"), "{error}");
        }
        let live = LIVE.map(|file| content(&folder, file));
        let kept = kept_damaged_copies(&descriptor).unwrap();
        // The disk still fails.
        assert!(with_full_disk_at(point, || give_up(&folder)).unwrap());
        assert!(live == LIVE.map(|file| content(&folder, file)));
        assert_eq!(files(&folder), ["damaged-store", "store.db"]);
        assert_eq!(kept_damaged_copies(&descriptor).unwrap(), kept);
        assert_eq!(kept.len(), 1);
        let store = with_full_disk_at(point, || open(&folder)).unwrap();
        assert_eq!(store.finished_repair().unwrap(), None);
    }
}

#[test]
fn giving_up_doesnt_need_what_an_open_cant_read() {
    for asked in ["marker.json", "exchange.json", "finished.json", "new.db"] {
        let folder = damaged();
        stopped_at(&folder.store(), KEPT);
        let live = LIVE.map(|file| content(&folder, file));
        assert!(live.iter().all(Option::is_some));
        let path = work(&folder, asked);
        // An open fails as long as this stays so.
        let error = with_no_answer_about(&path, || open(&folder).map(drop)).unwrap_err();
        assert!(error.to_string().contains("give_up_cut_repair"), "{error}");
        if asked != "exchange.json" && asked != "new.db" {
            assert!(with_no_answer_about(&path, || give_up(&folder)).unwrap());
        } else {
            assert!(give_up(&folder).unwrap());
        }
        assert!(live == LIVE.map(|file| content(&folder, file)), "{asked}");
        assert!(!work(&folder, "marker.json").exists(), "{asked}");
        assert!(is_damaged(&folder.store()));
    }
    // With a note that can't be understood and no new database, no open can tell
    // whether the repair was finished.
    let folder = damaged();
    stopped_at(&folder.store(), IN_PLACE);
    std::fs::write(work(&folder, "exchange.json"), "{").unwrap();
    assert!(open(&folder).is_err());
    assert!(give_up(&folder).unwrap());
    assert!(!is_damaged(&folder.store()));
    drop(open(&folder).unwrap());
}

#[test]
fn giving_up_changes_nothing_where_the_next_open_would_do_harm() {
    type Spoil = fn(&Folder);
    let gone: Spoil = |folder| std::fs::remove_file(folder.store()).unwrap();
    let empty: Spoil = |folder| std::fs::write(folder.store(), "").unwrap();
    // A power cut can keep the rename and lose the removal of the log before it.
    let old_log: Spoil = |folder| {
        let kept = kept_damaged_copies(&descriptor(&folder.store())).unwrap();
        let copy = folder.0.join("store/damaged-store").join(&kept[0].name);
        let log = folder.0.join("store/store.db-wal");
        std::fs::copy(copy.join("store.db-wal"), log).unwrap();
    };
    for spoil in [gone, empty, old_log] {
        let folder = damaged();
        stopped_at(&folder.store(), IN_PLACE);
        spoil(&folder);
        let live = LIVE.map(|file| content(&folder, file));
        let error = give_up(&folder).unwrap_err();
        assert!(error.is_damaged(), "{error:?}");
        assert!(error.to_string().contains("restore_database"), "{error}");
        assert!(live == LIVE.map(|file| content(&folder, file)));
        assert!(work(&folder, "exchange.json").exists());
        assert!(work(&folder, "report.json").exists());
    }
}

#[test]
fn only_a_cut_repair_of_the_same_owner_is_given_up() {
    assert!(!give_up(&fresh()).unwrap());
    let folder = repaired();
    assert!(!give_up(&folder).unwrap());
    assert!(open(&folder).unwrap().finished_repair().unwrap().is_some());

    let folder = damaged();
    stopped_at(&folder.store(), KEPT);
    let marker = work(&folder, "marker.json");
    let text = std::fs::read_to_string(&marker).unwrap();
    std::fs::write(&marker, text.replace("sample", "another")).unwrap();
    assert!(!give_up(&folder).unwrap());
    assert!(work(&folder, "new.db").exists());
}
