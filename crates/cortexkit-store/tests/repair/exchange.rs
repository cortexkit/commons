//! The new database takes the damaged one's place: who is kept out, in which order
//! it happens, and a disk that is full.

use std::{
    cell::Cell,
    path::Path,
    process::{Child, Command},
    time::{Duration, Instant},
};

use cortexkit_store::{
    kept_damaged_copies, open_sqlite, open_sqlite_with,
    repair::{
        kit::{
            file_steps, leave_wal, with_full_disk_at, with_room_for, with_somebody_at, Damager,
            PageUse, BEFORE_LOCK, FIRST_IN_EXCHANGE, FULL, IN_PLACE,
        },
        refusal, repair_sqlite, Missing, RepairEnd, RepairRefusal, RepairRules, Settled, TableRule,
    },
    SqliteOpenOptions, StoreError,
};
use rusqlite::{Connection, Transaction};

use crate::{
    interrupted::{damaged, files, is_damaged, stopped_at},
    sample::{descriptor, fresh, repair, Folder, Rules},
};

const HELD: &str = "CORTEXKIT_STORE_TEST_HELD";

/// Not a test of its own: has a database open in another process until the file
/// beside it is gone.
#[test]
#[ignore = "run by the other tests of this file"]
fn holder() {
    let path = std::env::var(HELD).unwrap();
    let conn = Connection::open(&path).unwrap();
    count(&conn);
    conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    let sign = format!("{path}.held");
    std::fs::write(&sign, "").unwrap();
    while Path::new(&sign).exists() {
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Holder(Child, String);

fn hold(path: &Path) -> Holder {
    let sign = format!("{}.held", path.display());
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "exchange::holder", "--ignored"])
        .env(HELD, path)
        .spawn()
        .unwrap();
    let begun = Instant::now();
    while !Path::new(&sign).exists() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    Holder(child, sign)
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.1);
        let _ = self.0.wait();
    }
}

fn count(conn: &Connection) -> i64 {
    conn.query_row("SELECT count(*) FROM sent", [], |row| row.get(0))
        .unwrap()
}

/// Runs something in the middle of a repair: it has looked for other connections
/// once, and the exchange is still to come.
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

fn refused(end: RepairEnd) -> String {
    match end {
        RepairEnd::NotRepairable(refused) => refused.code.into_owned(),
        end => panic!("{end:?}"),
    }
}

fn both(folder: &Folder) -> (Vec<u8>, Vec<u8>) {
    (
        std::fs::read(folder.store()).unwrap(),
        std::fs::read(folder.0.join("store/store.db-wal")).unwrap(),
    )
}

#[test]
fn a_repair_doesnt_replace_a_database_that_somebody_has_open() {
    // Another process, from the beginning and only since the repair began.
    let folder = damaged();
    let before = both(&folder);
    let holder = hold(&folder.store());
    assert_eq!(refused(repair(&folder.store())), refusal::FILES_IN_USE);
    drop(holder);
    assert!(before == both(&folder));

    let holder = Cell::new(None);
    let begin = || holder.set(Some(hold(&folder.store())));
    let descriptor = descriptor(&folder.store());
    let end = repair_sqlite(&descriptor, &Meanwhile(&begin), &mut |_| {}).unwrap();
    assert_eq!(refused(end), refusal::FILES_IN_USE);
    drop(holder.take());
    assert!(before == both(&folder));
    assert_eq!(kept_damaged_copies(&descriptor).unwrap(), []);

    // Another connection of this process.
    let conn = Connection::open(folder.store()).unwrap();
    count(&conn);
    assert_eq!(refused(repair(&folder.store())), refusal::FILES_IN_USE);
    conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    drop(conn);
    assert!(before == both(&folder));
    assert!(matches!(repair(&folder.store()), RepairEnd::Repaired(_)));
}

const VISITED: &str = "CORTEXKIT_STORE_TEST_VISITED";

/// Not a test of its own: another process that wants a database for itself.
#[test]
#[ignore = "run by the other tests of this file"]
fn visitor() {
    let conn = Connection::open(std::env::var(VISITED).unwrap()).unwrap();
    conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    let taken = conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT");
    std::process::exit(if taken.is_ok() { TAKEN } else { REFUSED });
}

const TAKEN: i32 = 87;
const REFUSED: i32 = 88;

/// Whether another process can have the database for itself, as SQLite does before
/// it deletes a log.
fn is_free(path: &Path) -> bool {
    let ended = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "exchange::visitor", "--ignored"])
        .env(VISITED, path)
        .output()
        .unwrap();
    match ended.status.code() {
        Some(TAKEN) => true,
        Some(REFUSED) => false,
        _ => panic!("{ended:?}"),
    }
}

/// On Unix, closing any descriptor of a file drops all locks that the process has
/// on it. SQLite's would go with a file that a repair reads. The next process
/// could then take itself for the last user and delete the log.
#[test]
fn a_look_at_the_database_leaves_the_locks_of_this_process() {
    type Look = fn(&Path);
    let repairs: Look = |path| assert_eq!(refused(repair(path)), refusal::FILES_IN_USE);
    let opens: Look = |path| {
        let options = SqliteOpenOptions {
            busy_timeout: Duration::from_millis(50),
            ..SqliteOpenOptions::default()
        };
        let error = open_sqlite_with(&descriptor(path), options)
            .map(drop)
            .unwrap_err();
        assert!(matches!(error, StoreError::Lease(_)), "{error:?}");
    };
    for (cut_at, look) in [
        (None, repairs),
        (Some(FIRST_IN_EXCHANGE), opens),
        (Some(IN_PLACE), opens),
    ] {
        let folder = damaged();
        if let Some(point) = cut_at {
            stopped_at(&folder.store(), point);
        }
        let conn = Connection::open(folder.store()).unwrap();
        // The new database has no `-wal` before a store has opened it once.
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        count(&conn);
        assert!(!is_free(&folder.store()));
        look(&folder.store());
        assert!(
            !is_free(&folder.store()),
            "{cut_at:?}: the lock of an open connection is gone"
        );
        drop(conn);
        assert!(is_free(&folder.store()));
    }
}

/// Somebody has the database open when the exchange begins, and leaves. The next
/// one writes a new log. An open that looked at the old, empty log before it had
/// the lock would delete the new one.
#[test]
fn a_log_that_is_newer_than_the_look_isnt_deleted() {
    let folder = fresh();
    let mut damager = Damager::new(&folder.store(), 40).unwrap();
    let page = damager.any_page_of("messages", PageUse::Leaf).unwrap();
    damager.zeros(page).unwrap();
    stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
    let first = Connection::open(folder.store()).unwrap();
    count(&first);
    let path = folder.store();
    let somebody = move || {
        drop(first);
        leave_wal(&path, |conn| {
            conn.execute("INSERT INTO sent VALUES (900009, 'newer', 1)", [])
                .map(drop)
        })
        .unwrap();
    };
    let descriptor = descriptor(&folder.store());
    let store = with_somebody_at(BEFORE_LOCK, somebody, || open_sqlite(&descriptor)).unwrap();
    let there = store
        .with_conn(|conn| {
            let sql = "SELECT EXISTS(SELECT 1 FROM sent WHERE id = 900009)";
            conn.query_row(sql, [], |row| row.get::<_, bool>(0))
        })
        .unwrap();
    assert!(there, "a confirmed commit is gone");
    assert_eq!(store.finished_repair().unwrap(), None);
}

/// Windows doesn't rename over a file that somebody has open in this way. Before
/// the repair tries again, others can write.
#[cfg(windows)]
#[test]
fn a_commit_between_two_attempts_to_rename_isnt_lost() {
    use cortexkit_store::repair::kit::RENAME_REFUSED;
    use std::os::windows::fs::OpenOptionsExt;
    let folder = damaged();
    let path = folder.store();
    // Reading and writing are shared, renaming isn't.
    let handle = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&path)
        .unwrap();
    let writes = move || {
        let conn = Connection::open(&path).unwrap();
        conn.execute("INSERT INTO sent VALUES (900011, 'between', 1)", [])
            .unwrap();
        drop(conn);
        drop(handle);
    };
    let descriptor = descriptor(&folder.store());
    let end = with_somebody_at(RENAME_REFUSED, writes, || {
        repair_sqlite(&descriptor, &Rules, &mut |_| {}).unwrap()
    });
    assert_eq!(refused(end), refusal::FILES_CHANGED);
    let there: bool = Connection::open(folder.store())
        .unwrap()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sent WHERE id = 900011)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(there, "a confirmed commit is gone");
}

#[test]
fn a_commit_during_the_repair_isnt_lost() {
    let folder = damaged();
    let write = || {
        leave_wal(&folder.store(), |conn| {
            conn.execute("INSERT INTO sent VALUES (900005, 'meanwhile', 1)", [])
                .map(drop)
        })
        .unwrap();
    };
    let descriptor = descriptor(&folder.store());
    let end = repair_sqlite(&descriptor, &Meanwhile(&write), &mut |_| {}).unwrap();
    assert_eq!(refused(end), refusal::FILES_CHANGED);
    let store = open_sqlite(&descriptor).unwrap();
    let there: bool = store
        .with_conn(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sent WHERE id = 900005)",
                [],
                |row| row.get(0),
            )
        })
        .unwrap();
    assert!(there);
}

/// A connection takes no lock before it first reads, so the repair can't see it.
/// What it has open is the replaced file.
#[cfg(unix)]
#[test]
fn a_connection_that_has_waited_through_the_exchange_does_no_harm() {
    use cortexkit_store::repair::kit::Contents;
    let folder = damaged();
    let descriptor = descriptor(&folder.store());
    let waiting = Connection::open(folder.store()).unwrap();
    assert!(matches!(repair(&folder.store()), RepairEnd::Repaired(_)));
    let repaired = Contents::read(&folder.store()).unwrap();
    for new_store_is_open in [false, true] {
        let store = new_store_is_open.then(|| open_sqlite(&descriptor).unwrap());
        let written = waiting.execute("INSERT INTO sent VALUES (900007, 'late', 1)", []);
        assert!(written.is_err(), "it has written to a file without a name");
        drop(store);
        assert!(!is_damaged(&folder.store()));
        assert!(Contents::read(&folder.store()).unwrap() == repaired);
    }
}

#[test]
fn an_open_waits_with_a_cut_repair_until_nobody_has_the_database() {
    let folder = damaged();
    stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
    let before = both(&folder);
    let holder = hold(&folder.store());
    let options = SqliteOpenOptions {
        busy_timeout: Duration::from_millis(50),
        ..SqliteOpenOptions::default()
    };
    let open = || open_sqlite_with(&descriptor(&folder.store()), options);
    let error = open().map(drop).unwrap_err();
    assert!(matches!(error, StoreError::Lease(_)), "{error:?}");
    drop(holder);
    assert!(before == both(&folder));
    assert!(open().unwrap().finished_repair().unwrap().is_some());
}

/// A transaction of plain SQLite in rollback mode that was cut: its journal is
/// there and the database is still as it was.
#[test]
fn a_rollback_journal_ends_the_exchange() {
    let folder = damaged();
    stopped_at(&folder.store(), "exchange: the -wal is gone");
    std::fs::write(folder.0.join("store/store.db-journal"), [1; 600]).unwrap();
    let store = open_sqlite(&descriptor(&folder.store())).unwrap();
    assert_eq!(store.finished_repair().unwrap(), None);
    drop(store);
    assert!(is_damaged(&folder.store()));

    std::fs::write(folder.0.join("store/store.db-journal"), [1; 600]).unwrap();
    assert_eq!(
        refused(repair(&folder.store())),
        refusal::UNFINISHED_TRANSACTION
    );
}

/// What a power cut leaves depends on the order of these steps, and the tests
/// that end the process can't see it.
#[test]
fn every_step_is_on_the_disk_before_the_next_one_needs_it() {
    let folder = damaged();
    let descriptor = descriptor(&folder.store());
    let (end, steps) = file_steps(|| repair_sqlite(&descriptor, &Rules, &mut |_| {}).unwrap());
    let RepairEnd::Repaired(report) = end else {
        panic!("{end:?}");
    };
    let store = folder.store().parent().unwrap().to_path_buf();
    let steps: Vec<String> = steps
        .iter()
        .map(|(what, path)| {
            let path = path.strip_prefix(&store).unwrap().display().to_string();
            let path = path
                .replace(&report.kept.name, "NAME")
                .replace("store.db.cortexkit-repair", "R")
                .replace(std::path::MAIN_SEPARATOR, "/");
            format!("{what} {path}").trim_end().to_owned()
        })
        // The lock and what isn't needed any more can go in any order.
        .filter(|step| !step.ends_with(".lease") && !step.starts_with("remove R/copy/"))
        .collect();
    assert_eq!(
        steps,
        [
            // The folder is marked before anything else is in it.
            "sync R/marker.json.partial",
            "rename to R/marker.json",
            "sync folder R",
            "sync folder",
            // The copy and the new database are complete.
            "sync R/copy/store.db",
            "sync R/copy/store.db-wal",
            "sync R/new.db",
            "sync folder R",
            "sync R/report.json.partial",
            "rename to R/report.json",
            "sync folder R",
            // Only now is there a note.
            "sync R/exchange.json.partial",
            "rename to R/exchange.json",
            "sync folder R",
            "sync folder R/copy",
            "rename to damaged-store/NAME",
            "sync folder damaged-store",
            "sync folder",
            // The log is on the disk before the database changes, and the
            // database before the log goes.
            "sync store.db-wal",
            "sync store.db",
            "remove store.db-shm",
            "remove store.db-wal",
            "sync folder",
            "rename to store.db",
            "sync folder",
            "sync folder R",
            "rename to R/finished.json",
            "sync folder R",
        ]
    );
}

#[test]
fn a_disk_that_gets_full_ends_the_repair_without_a_change() {
    let healthy_after = |folder: &Folder| {
        assert!(matches!(repair(&folder.store()), RepairEnd::Repaired(_)));
        assert!(!is_damaged(&folder.store()));
    };
    for point in FULL {
        let folder = damaged();
        let before = both(&folder);
        let end = with_full_disk_at(point, || repair(&folder.store()));
        assert!(matches!(end, RepairEnd::NoSpace { .. }), "{point}: {end:?}");
        // The last one is behind the checkpoint, which loses nothing either.
        if point != FULL.last().unwrap() {
            assert!(before == both(&folder), "{point}");
        }
        // Nothing is left of it, also no copy of the whole database, which would
        // keep the disk full.
        assert!(!files(&folder).contains(&"store.db.cortexkit-repair".into()));
        let kept = kept_damaged_copies(&descriptor(&folder.store())).unwrap();
        assert_eq!(kept, [], "{point}");
        healthy_after(&folder);
    }
    // SQLite's own writes to the new database.
    for pages in [1, 40, 400, 800] {
        let folder = damaged();
        let before = both(&folder);
        let end = with_room_for(pages, || repair(&folder.store()));
        assert!(matches!(end, RepairEnd::NoSpace { .. }), "{pages}: {end:?}");
        assert!(before == both(&folder), "{pages}");
        let left = files(&folder);
        assert!(left
            .iter()
            .all(|name| name.starts_with("store.db-") || name == "store.db"));
        healthy_after(&folder);
    }
    // At the next open, the damaged database stays and nobody is kept waiting.
    let folder = damaged();
    stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
    let point = "exchange: the new database takes its place";
    let store = with_full_disk_at(point, || open_sqlite(&descriptor(&folder.store()))).unwrap();
    assert_eq!(store.finished_repair().unwrap(), None);
    drop(store);
    assert!(is_damaged(&folder.store()));
    healthy_after(&folder);
}

#[test]
fn a_cut_repair_isnt_finished_without_its_kept_copy() {
    let folder = damaged();
    let descriptor = descriptor(&folder.store());
    stopped_at(&folder.store(), "exchange: the copy is kept");
    let kept = kept_damaged_copies(&descriptor).unwrap();
    let copy = folder.0.join("store/damaged-store").join(&kept[0].name);
    std::fs::remove_dir_all(copy).unwrap();
    let store = open_sqlite(&descriptor).unwrap();
    assert_eq!(store.finished_repair().unwrap(), None);
    drop(store);
    assert!(is_damaged(&folder.store()));
    assert!(!files(&folder).contains(&"store.db.cortexkit-repair".into()));
}
