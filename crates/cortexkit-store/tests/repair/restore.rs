//! A backup takes the place of a database, whole or not at all, and the old
//! database leaves with everything that belongs to it.

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

use cortexkit_store::{
    acquire_store_lease, delete_damaged_copy, delete_expired_damaged_copies, kept_damaged_copies,
    open_sqlite,
    repair::kit::{
        leave_wal, make_unreadable, with_full_disk_at, Contents, RESTORED, RESTORE_FAILS,
        RESTORE_STOPS, RESTORE_UNCONFIRMED, STOPPED, STOP_AT,
    },
    KeptCopy, KeptKind, StoreError,
};
use rusqlite::Connection;

use crate::{
    finish::{repaired, work, KEPT},
    interrupted::{damaged, files, stopped_at},
    sample::{descriptor, fresh, Folder},
};

const STORE: &str = "CORTEXKIT_STORE_TEST_RESTORED";
const BACKUP: &str = "CORTEXKIT_STORE_TEST_BACKUP";

fn restore(store: &Path, backup: &Path) -> Result<Option<KeptCopy>, StoreError> {
    acquire_store_lease(&descriptor(store))?.restore_database(backup)
}

/// Not a test of its own: a restore in another process, which is killed.
#[test]
#[ignore = "run by the other tests of this file"]
fn child() {
    let path = |name| PathBuf::from(std::env::var(name).unwrap());
    restore(&path(STORE), &path(BACKUP)).unwrap();
}

/// A backup with a row that only it has.
fn backup() -> Folder {
    let folder = fresh();
    let conn = Connection::open(folder.store()).unwrap();
    conn.execute("INSERT INTO sent VALUES (900031, 'of the backup', 1)", [])
        .unwrap();
    folder
}

/// The store and everything beside it, each file with its content. SQLite's index of
/// the log is left out: SQLite writes it anew whenever it looks who is there.
fn everything(folder: &Folder) -> Vec<(String, Vec<u8>)> {
    let content = |name: &String| std::fs::read(folder.0.join("store").join(name)).unwrap();
    files(folder)
        .iter()
        .filter(|name| !name.ends_with("-shm"))
        .map(|name| (name.clone(), content(name)))
        .collect()
}

fn is_backup(folder: &Folder, backup: &Folder) -> bool {
    Contents::read(&folder.store()).unwrap() == Contents::read(&backup.store()).unwrap()
}

/// Rows of `sent` that only the old log or only the backup has.
fn rows(path: &Path) -> rusqlite::Result<(i64, i64)> {
    let conn = Connection::open(path)?;
    let count = |id: i64| {
        let sql = "SELECT count(*) FROM sent WHERE id = ?1";
        conn.query_row(sql, [id], |row| row.get(0))
    };
    Ok((count(900001)?, count(900031)?))
}

#[test]
fn the_old_log_goes_with_the_old_database() {
    let (folder, backup) = (damaged(), backup());
    let old = everything(&folder);
    let names: Vec<_> = old.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["store.db", "store.db-wal"]);
    let kept = restore(&folder.store(), &backup.store()).unwrap().unwrap();
    assert_eq!(files(&folder), ["damaged-store", "store.db"]);
    assert!(is_backup(&folder, &backup));
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    assert!(is_backup(&folder, &backup));

    assert_eq!(kept.kind, KeptKind::Database);
    let descriptor = descriptor(&folder.store());
    let listed = kept_damaged_copies(&descriptor).unwrap();
    assert_eq!(listed, std::slice::from_ref(&kept));
    let there = folder.0.join("store/damaged-store").join(&kept.name);
    for (name, content) in old {
        assert!(
            std::fs::read(there.join(&name)).unwrap() == content,
            "{name}"
        );
    }
    assert!(!there.join("restored.partial").exists());
    assert!(!there.join("placeholder.partial").exists());
    assert!(delete_damaged_copy(&descriptor, &kept.name).unwrap());
    assert_eq!(files(&folder), ["store.db"]);
}

/// What the function is for: the same by hand, with the old log left where it is.
#[test]
fn replacing_only_the_database_lets_the_old_log_into_the_backup() {
    let (folder, backup) = (damaged(), backup());
    std::fs::copy(backup.store(), folder.store()).unwrap();
    assert!(!is_backup(&folder, &backup));
}

#[test]
fn whatever_state_the_old_database_is_in_it_leaves() {
    type Spoil = fn(&Path);
    let journal: Spoil = |path| {
        std::fs::write(path.with_file_name("store.db-journal"), [7; 600]).unwrap();
    };
    let noise: Spoil = |path| std::fs::write(path, [7; 9000]).unwrap();
    let empty: Spoil = |path| std::fs::write(path, "").unwrap();
    for spoil in [journal, noise, empty] {
        let (folder, backup) = (damaged(), backup());
        spoil(&folder.store());
        let old = everything(&folder);
        let kept = restore(&folder.store(), &backup.store()).unwrap().unwrap();
        assert!(is_backup(&folder, &backup));
        assert_eq!(files(&folder), ["damaged-store", "store.db"]);
        let there = folder.0.join("store/damaged-store").join(&kept.name);
        for (name, content) in &old {
            assert!(
                std::fs::read(there.join(name)).unwrap() == *content,
                "{name}"
            );
        }
        assert!(delete_damaged_copy(&descriptor(&folder.store()), &kept.name).unwrap());
        assert_eq!(files(&folder), ["store.db"]);
    }
    // The log alone can be all that is left.
    let (folder, second) = (damaged(), backup());
    std::fs::remove_file(folder.store()).unwrap();
    let log = std::fs::read(folder.0.join("store/store.db-wal")).unwrap();
    let kept = restore(&folder.store(), &second.store()).unwrap().unwrap();
    assert_eq!(kept.kind, KeptKind::WriteAheadLog);
    let there = folder.0.join("store/damaged-store").join(&kept.name);
    assert!(std::fs::read(there.join("store.db-wal")).unwrap() == log);
    assert!(is_backup(&folder, &second));
    // And where nothing was, nothing is kept.
    let folder = Folder::new();
    std::fs::create_dir_all(folder.store().parent().unwrap()).unwrap();
    assert_eq!(restore(&folder.store(), &second.store()).unwrap(), None);
    assert_eq!(files(&folder), ["store.db"]);
    assert!(is_backup(&folder, &second));
}

/// Plain SQLite stands for every program here, also for those with an older version
/// of this crate.
#[test]
fn a_restore_that_was_cut_is_never_taken_for_a_database() {
    let backup = backup();
    for point in RESTORE_STOPS {
        let folder = damaged();
        let ended = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "restore::child", "--ignored"])
            .env(STORE, folder.store())
            .env(BACKUP, backup.store())
            .env(STOP_AT, point)
            .output()
            .unwrap();
        assert_eq!(ended.status.code(), Some(STOPPED), "{point}: {ended:?}");
        let has_placeholder = std::fs::read(folder.store()).unwrap().starts_with(b"This");
        // The look itself can change something, so it gets a copy.
        let look = Folder::new();
        std::fs::create_dir_all(look.store().parent().unwrap()).unwrap();
        for name in files(&folder)
            .iter()
            .filter(|name| *name != "damaged-store")
        {
            let from = folder.0.join("store").join(name);
            std::fs::copy(from, look.0.join("store").join(name)).unwrap();
        }
        match rows(&look.store()) {
            Ok((1, 0)) => assert!(!has_placeholder, "{point}"),
            Ok((0, 1)) => assert_eq!(*point, RESTORED),
            Ok(other) => panic!("{point}: {other:?} is neither of both"),
            Err(_) => {
                assert!(has_placeholder, "{point}");
                let error = open_sqlite(&descriptor(&look.store())).map(drop);
                assert!(error.unwrap_err().is_damaged(), "{point}");
            }
        }
        restore(&folder.store(), &backup.store()).unwrap();
        assert!(is_backup(&folder, &backup), "{point}");
        // The folders that the cut restore and the second one have kept can be deleted
        // completely.
        let later = SystemTime::now() + Duration::from_secs(90 * 24 * 60 * 60);
        delete_expired_damaged_copies(&descriptor(&folder.store()), later).unwrap();
        assert_eq!(files(&folder), ["store.db"], "{point}");
    }
}

#[test]
fn a_restore_that_fails_changes_nothing() {
    let backup = backup();
    for is_there in [true, false] {
        for point in RESTORE_FAILS {
            let folder = damaged();
            if !is_there {
                std::fs::remove_file(folder.store()).unwrap();
            }
            let old = everything(&folder);
            let failed = with_full_disk_at(point, || restore(&folder.store(), &backup.store()));
            assert!(
                matches!(failed, Err(StoreError::Io(_))),
                "{point}: {failed:?}"
            );
            assert!(everything(&folder) == old, "{point}: {:?}", files(&folder));
        }
    }
    // A backup that the disk can't read is no backup.
    let folder = damaged();
    let bad = self::backup();
    let path = std::fs::canonicalize(bad.store()).unwrap();
    make_unreadable(&path, 40_000..41_000);
    assert!(restore(&folder.store(), &bad.store()).is_err());
    assert_eq!(rows(&folder.store()).unwrap(), (1, 0));

    // Once it has the name, it stays, and the error says so.
    let folder = damaged();
    let failed = with_full_disk_at(RESTORE_UNCONFIRMED, || {
        restore(&folder.store(), &backup.store())
    });
    let error = failed.unwrap_err().to_string();
    assert!(error.contains("is in its place"), "{error}");
    assert!(is_backup(&folder, &backup));
}

#[test]
fn nothing_is_replaced_while_somebody_has_it_open() {
    let (folder, backup) = (damaged(), backup());
    let conn = Connection::open(folder.store()).unwrap();
    let count = |conn: &Connection| -> i64 {
        conn.query_row("SELECT count(*) FROM sent", [], |row| row.get(0))
            .unwrap()
    };
    let before = count(&conn);
    let error = restore(&folder.store(), &backup.store()).unwrap_err();
    assert!(matches!(error, StoreError::Lease(_)), "{error:?}");
    conn.execute("INSERT INTO sent VALUES (900033, 'still here', 1)", [])
        .unwrap();
    drop(conn);
    let conn = Connection::open(folder.store()).unwrap();
    assert_eq!(count(&conn), before + 1);
    assert_eq!(
        kept_damaged_copies(&descriptor(&folder.store())).unwrap(),
        []
    );
}

#[test]
fn only_a_whole_database_in_one_file_is_a_backup() {
    let with_log = fresh();
    leave_wal(&with_log.store(), |conn| {
        conn.execute("INSERT INTO sent VALUES (900035, 'in the log', 1)", [])
            .map(drop)
    })
    .unwrap();
    let text = fresh();
    std::fs::write(text.store(), "a letter".repeat(1000)).unwrap();
    let empty = fresh();
    std::fs::write(empty.store(), "").unwrap();
    let folder = damaged();
    for path in [
        with_log.store(),
        text.store(),
        empty.store(),
        folder.store(),
        folder.0.join("nothing"),
    ] {
        let old = everything(&folder);
        let error = restore(&folder.store(), &path).unwrap_err();
        assert!(
            matches!(error, StoreError::Backend(_) | StoreError::Io(_)),
            "{error:?}"
        );
        assert!(everything(&folder) == old);
    }
}

/// A repair that was cut would go on with the next open, and the report of a
/// finished one would be told for the backup.
#[test]
fn a_restore_ends_the_repair_of_the_old_database() {
    let cut = damaged();
    stopped_at(&cut.store(), KEPT);
    let gone = damaged();
    stopped_at(&gone.store(), KEPT);
    std::fs::remove_file(gone.store()).unwrap();
    for folder in [cut, gone, repaired()] {
        let descriptor = descriptor(&folder.store());
        let before = kept_damaged_copies(&descriptor).unwrap();
        assert_eq!(before.len(), 1);
        let backup = backup();
        restore(&folder.store(), &backup.store()).unwrap();
        assert!(!work(&folder, "marker.json").exists());
        let store = open_sqlite(&descriptor).unwrap();
        assert_eq!(store.finished_repair().unwrap(), None);
        drop(store);
        assert!(is_backup(&folder, &backup));
        let after = kept_damaged_copies(&descriptor).unwrap();
        assert_eq!(after.len(), 2);
        assert!(after.contains(&before[0]));
    }
}
