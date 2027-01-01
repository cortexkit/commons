//! The process ends at every point of a repair. The next open leaves either the
//! damaged database exactly as it was or the finished new one.

use std::{collections::BTreeMap, path::Path, process::Command, sync::OnceLock};

use cortexkit_store::{
    kept_damaged_copies, open_sqlite,
    repair::{
        acknowledge_repair,
        kit::{
            leave_wal, wal_entries, Contents, Damager, PageUse, FIRST_IN_EXCHANGE, IN_PLACE,
            STOPPED, STOPS, STOP_AT,
        },
        repair_sqlite, RepairEnd,
    },
    StoreError,
};
use rusqlite::Connection;

use crate::sample::{descriptor, fresh, repair, repair_and_compare, Folder, Rules};

const STORE: &str = "CORTEXKIT_STORE_TEST_PATH";

/// Not a test of its own: [`stopped_at`] runs it in another process.
#[test]
#[ignore = "run by the other tests of this file"]
fn child() {
    let path = std::env::var(STORE).unwrap();
    repair(Path::new(&path));
}

pub fn stopped_at(path: &Path, point: &str) {
    let ended = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "interrupted::child", "--ignored"])
        .env(STORE, path)
        .env(STOP_AT, point)
        .output()
        .unwrap();
    assert_eq!(ended.status.code(), Some(STOPPED), "{point}: {ended:?}");
}

/// A damaged database whose newest commits are still in its `-wal`.
pub fn damaged() -> Folder {
    let folder = fresh();
    write_to_wal(&folder.store());
    let mut damager = {
        // The damage is chosen in the healthy main file, which the write above
        // hasn't changed.
        let twin = fresh();
        Damager::new(&twin.store(), 40).unwrap()
    };
    let page = damager.any_page_of("messages", PageUse::Leaf).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .open(folder.store())
        .unwrap();
    use std::io::{Seek, SeekFrom, Write};
    file.seek(SeekFrom::Start(damager.bytes_of(page).start))
        .unwrap();
    file.write_all(&vec![0; 4096]).unwrap();
    folder
}

fn write_to_wal(path: &Path) {
    leave_wal(path, |conn| {
        conn.execute("UPDATE chats SET title = title || ' (newest)'", [])?;
        conn.execute("INSERT INTO sent VALUES (900001, 'newest', 1)", [])
            .map(drop)
    })
    .unwrap();
}

/// What the healthy database holds with the commits of [`write_to_wal`].
fn healthy_with_wal() -> &'static Contents {
    static CONTENTS: OnceLock<Contents> = OnceLock::new();
    CONTENTS.get_or_init(|| {
        let folder = fresh();
        write_to_wal(&folder.store());
        Contents::read(&folder.store()).unwrap()
    })
}

/// What an uninterrupted repair makes of [`damaged`].
fn repaired() -> &'static Contents {
    static CONTENTS: OnceLock<Contents> = OnceLock::new();
    CONTENTS.get_or_init(|| {
        let folder = damaged();
        let (end, wrong) = repair_and_compare(&folder.store(), healthy_with_wal());
        assert!(matches!(end, RepairEnd::Repaired(_)), "{end:?}");
        assert_eq!(wrong, [""; 0]);
        // The comparison has tried the triggers; read it as the repair left it.
        let folder = damaged();
        repair(&folder.store());
        Contents::read(&folder.store()).unwrap()
    })
}

pub fn files(folder: &Folder) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder.store().parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.ends_with(".lease"))
        .collect();
    names.sort();
    names
}

pub fn is_damaged(path: &Path) -> bool {
    let conn = Connection::open(path).unwrap();
    let found: String = conn
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .unwrap();
    found != "ok"
}

fn newest(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT (SELECT count(*) FROM chats WHERE title LIKE '% (newest)') \
              + (SELECT count(*) FROM sent WHERE target = 'newest')",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

/// What [`newest`] counts in a finished repair: some chats are gone.
fn newest_in_repaired() -> i64 {
    let count = repaired().rows("chats").count() as i64 + 1;
    assert!((100..161).contains(&count), "{count}");
    count
}

fn reached(point: &str, milestone: &str) -> bool {
    let place = |wanted: &str| STOPS.iter().position(|one| *one == wanted).unwrap();
    place(point) >= place(milestone)
}

/// The files of a finished repair that nobody has acknowledged.
const FINISHED: [&str; 3] = ["damaged-store", "store.db", "store.db.cortexkit-repair"];

#[test]
fn an_open_after_a_cut_repair_finishes_it_or_leaves_no_trace() {
    for point in STOPS {
        let folder = damaged();
        let before = (
            std::fs::read(folder.store()).unwrap(),
            std::fs::read(folder.0.join("store/store.db-wal")).unwrap(),
        );
        stopped_at(&folder.store(), point);
        if !reached(point, FIRST_IN_EXCHANGE) {
            let now = (
                std::fs::read(folder.store()).unwrap(),
                std::fs::read(folder.0.join("store/store.db-wal")).unwrap(),
            );
            assert!(before == now, "{point}: the damaged files have changed");
        }
        assert!(folder.store().exists(), "{point}");

        let descriptor = descriptor(&folder.store());
        let store = open_sqlite(&descriptor).unwrap();
        let expected = if reached(point, FIRST_IN_EXCHANGE) {
            newest_in_repaired()
        } else {
            161
        };
        let found = store.with_conn(|conn| Ok(newest(conn))).unwrap();
        assert_eq!(found, expected, "{point}");
        assert_eq!(store.lost_commits(), None);
        let report = store.finished_repair().unwrap();
        drop(store);
        let kept = kept_damaged_copies(&descriptor).unwrap();
        if reached(point, FIRST_IN_EXCHANGE) {
            assert!(!is_damaged(&folder.store()), "{point}");
            assert!(
                Contents::read(&folder.store()).unwrap() == *repaired(),
                "{point}"
            );
            assert_eq!(kept.len(), 1);

            // The program hears what is missing although it was killed.
            let report = report.expect(point);
            assert_eq!(report.kept, kept[0]);
            assert!(
                report.missing.iter().any(|one| one.table == "messages")
                    && report.reindexed == ["found"]
                    && report.settled.is_some(),
                "{point}: {report:?}"
            );
            assert_eq!(files(&folder), FINISHED, "{point}");
            let again = repair_sqlite(&descriptor, &Rules, &mut |_| {}).unwrap();
            assert_eq!(again, RepairEnd::Repaired(report.clone()), "{point}");
            let store = open_sqlite(&descriptor).unwrap();
            assert_eq!(store.finished_repair().unwrap().as_ref(), Some(&report));
            assert!(!acknowledge_repair(&descriptor, "another").unwrap());
            assert!(acknowledge_repair(&descriptor, &report.kept.name).unwrap());
            assert_eq!(store.finished_repair().unwrap(), None);
            drop(store);
            assert!(!acknowledge_repair(&descriptor, &report.kept.name).unwrap());
            assert_eq!(files(&folder), ["damaged-store", "store.db"], "{point}");
            assert_eq!(repair(&folder.store()), RepairEnd::NotDamaged);
        } else {
            assert_eq!(report, None, "{point}");
            assert!(is_damaged(&folder.store()), "{point}");
            // A repair that changed nothing leaves no copy of the whole database.
            assert_eq!(kept, [], "{point}");
            let mut left = files(&folder);
            // Nothing proves yet that a repair has made the folder. The next one
            // uses it.
            if point == &"begin: the folder is there" {
                assert_eq!(left.pop().unwrap(), "store.db.cortexkit-repair");
            }
            assert_eq!(left, ["store.db"], "{point}");
            // The damage is as repairable as before.
            let end = repair(&folder.store());
            assert!(matches!(end, RepairEnd::Repaired(_)), "{point}: {end:?}");
            assert!(
                Contents::read(&folder.store()).unwrap() == *repaired(),
                "{point}"
            );
        }
    }
}

/// Write the newest content of every second page of the `-wal` into the
/// database, as a checkpoint that a crash cut.
fn cut_checkpoint(folder: &Folder) {
    use std::io::{Seek, SeekFrom, Write};
    let log = std::fs::read(folder.0.join("store/store.db-wal")).unwrap();
    let entries = wal_entries(&folder.store()).unwrap();
    let newest: BTreeMap<u32, _> = entries
        .iter()
        .map(|entry| (entry.page, entry.content.clone()))
        .collect();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .open(folder.store())
        .unwrap();
    for (page, content) in newest.iter().step_by(2) {
        file.seek(SeekFrom::Start(u64::from(page - 1) * 4096))
            .unwrap();
        file.write_all(&log[content.start as usize..content.end as usize])
            .unwrap();
    }
}

#[test]
fn a_checkpoint_that_was_cut_is_finished() {
    for reads_between in [false, true] {
        let folder = damaged();
        stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
        cut_checkpoint(&folder);
        if reads_between {
            // Closing would finish the checkpoint and remove the log.
            leave_wal(&folder.store(), |conn| {
                assert_eq!(newest(conn), 161);
                Ok(())
            })
            .unwrap();
        }
        let store = open_sqlite(&descriptor(&folder.store())).unwrap();
        assert!(store.finished_repair().unwrap().is_some());
        drop(store);
        assert!(Contents::read(&folder.store()).unwrap() == *repaired());
    }
}

/// An older version of this crate doesn't know the note. A plain connection
/// stands in for it here: it opens whatever is there at each point of the
/// exchange. It must find a database as a whole, with the newest commits, and
/// what it writes must still be there afterwards.
#[test]
fn an_older_version_in_the_middle_of_the_exchange_loses_nothing() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Older {
        Reads,
        Writes,
        IsKilledAfterWriting,
    }
    let points = STOPS
        .iter()
        .filter(|point| reached(point, FIRST_IN_EXCHANGE));
    for point in points {
        for older in [Older::Reads, Older::Writes, Older::IsKilledAfterWriting] {
            let folder = damaged();
            stopped_at(&folder.store(), point);
            let write = |conn: &Connection| {
                let expected = if reached(point, IN_PLACE) {
                    newest_in_repaired()
                } else {
                    161
                };
                assert_eq!(newest(conn), expected, "{point}, {older:?}");
                if older != Older::Reads {
                    conn.execute("INSERT INTO sent VALUES (900003, 'older', 1)", [])?;
                }
                Ok(())
            };
            if older == Older::IsKilledAfterWriting {
                leave_wal(&folder.store(), write).unwrap();
            } else {
                write(&Connection::open(folder.store()).unwrap()).unwrap();
            }

            let store = open_sqlite(&descriptor(&folder.store())).unwrap();
            let (newest, written) = store
                .with_conn(|conn| {
                    let written: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM sent WHERE id = 900003)",
                        [],
                        |row| row.get(0),
                    )?;
                    Ok((newest(conn), written))
                })
                .unwrap();
            let is_reported = store.finished_repair().unwrap().is_some();
            drop(store);

            assert_eq!(written, older != Older::Reads, "{point}, {older:?}");
            // Whoever has written keeps the damaged database; the repair can run
            // again. Otherwise it is finished.
            let finished = older == Older::Reads || reached(point, IN_PLACE);
            let left: &[&str] = if finished { &FINISHED } else { &FINISHED[..2] };
            assert_eq!(files(&folder), left, "{point}, {older:?}");
            assert_eq!(is_reported, finished, "{point}, {older:?}");
            assert_eq!(!is_damaged(&folder.store()), finished, "{point}, {older:?}");
            let expected = if finished { newest_in_repaired() } else { 161 };
            assert_eq!(newest, expected, "{point}, {older:?}");
        }
    }
}

#[test]
fn a_look_from_outside_reports_a_cut_repair_and_changes_nothing() {
    let folder = damaged();
    stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
    let before = files(&folder);
    let error = cortexkit_store::read_schema_versions(&descriptor(&folder.store())).unwrap_err();
    let StoreError::SchemaVersionsUnavailable { reason } = error else {
        panic!("{error:?}");
    };
    assert!(reason.contains("repair"), "{reason}");
    assert_eq!(files(&folder), before);
}

#[test]
fn an_unusable_note_or_new_file_leaves_the_damaged_database() {
    // Without the note, nothing says which copy this repair has made, so it stays.
    for (spoil, left) in [
        ("exchange.json", &["damaged-store", "store.db"][..]),
        ("new.db", &["store.db"]),
    ] {
        let folder = damaged();
        stopped_at(&folder.store(), "exchange: the -wal is in the database");
        let spoilt = folder.0.join("store/store.db.cortexkit-repair").join(spoil);
        std::fs::write(spoilt, "{ \"format\": 1, \"da").unwrap();
        drop(open_sqlite(&descriptor(&folder.store())).unwrap());
        assert_eq!(files(&folder), left);
        assert!(is_damaged(&folder.store()));
    }
}
