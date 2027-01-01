//! Damage in the write-ahead log, at an open and in a repair.

use std::path::{Path, PathBuf};

use cortexkit_store::{
    acknowledge_lost_commits, delete_damaged_copy, delete_expired_damaged_copies,
    kept_damaged_copies, open_sqlite,
    repair::{
        kit::{
            bytes_read, damage_wal, leave_wal, look_at_wal, make_unreadable, wal_entries, Damager,
            PageUse, Random, WalEntry,
        },
        refusal, KeptKind, RepairEnd,
    },
    LostCommits, SqliteOpener, SqliteStore, StoreError,
};
use rusqlite::Connection;

use crate::sample::{descriptor, fresh, healthy, repair, repair_and_compare, Folder};

fn wal(folder: &Folder) -> PathBuf {
    folder.0.join("store/store.db-wal")
}

/// Three transactions in the `-wal`, the middle one with several entries.
fn with_commits() -> (Folder, Vec<WalEntry>) {
    let folder = fresh();
    leave_wal(&folder.store(), |conn| {
        conn.execute("INSERT INTO sent VALUES (900001, 'one', 1)", [])?;
        conn.execute("UPDATE chats SET title = title || '!'", [])?;
        conn.execute("INSERT INTO sent VALUES (900003, 'three', 1)", [])
            .map(drop)
    })
    .unwrap();
    let entries = wal_entries(&folder.store()).unwrap();
    assert_eq!(entries.iter().filter(|entry| entry.commits).count(), 3);
    (folder, entries)
}

fn sent(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM sent WHERE id > 900000", [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn commits(entries: &[WalEntry]) -> Vec<usize> {
    (0..entries.len())
        .filter(|nth| entries[*nth].commits)
        .collect()
}

/// Open the store with a look at the `-wal`.
fn look(folder: &Folder) -> SqliteStore {
    SqliteOpener::new(&descriptor(&folder.store()))
        .look_for_lost_commits()
        .open()
        .unwrap()
}

/// [`with_commits`] with damage in the first transaction.
fn with_a_loss(seed: u64) -> Folder {
    let (folder, entries) = with_commits();
    let first = entries[commits(&entries)[0]].content.clone();
    damage_wal(&folder.store(), first, &mut Random::new(seed)).unwrap();
    folder
}

/// The same with a sound transaction before the damage and two behind it, so that
/// the next commits go on in the same round. Returns where the damaged entry is.
fn with_a_loss_in_the_middle(seed: u64) -> (Folder, usize) {
    let (folder, entries) = with_commits();
    leave_wal(&folder.store(), |conn| {
        conn.execute("INSERT INTO sent VALUES (900005, 'four', 1)", [])
            .map(drop)
    })
    .unwrap();
    let second = commits(&entries)[0] + 1;
    let content = entries[second].content.clone();
    damage_wal(&folder.store(), content, &mut Random::new(seed)).unwrap();
    (folder, second)
}

/// End the store as a killed process does: nothing is written when it closes.
fn kill(store: SqliteStore, folder: &Folder) {
    let names = ["store/store.db", "store/store.db-wal", "store/store.db-shm"];
    let files = names.map(|name| std::fs::read(folder.0.join(name)).unwrap());
    drop(store);
    for (name, content) in names.iter().zip(files) {
        std::fs::write(folder.0.join(name), content).unwrap();
    }
}

fn copies(folder: &Folder) -> Vec<cortexkit_store::KeptCopy> {
    kept_damaged_copies(&descriptor(&folder.store())).unwrap()
}

#[test]
fn commits_behind_damage_are_reported_and_kept() {
    let folder = with_a_loss(1);
    let damaged = std::fs::read(wal(&folder)).unwrap();

    let store = look(&folder);
    let lost = store.lost_commits().unwrap().clone();
    assert!(lost.kept);
    let name = lost.name.unwrap();
    drop(store);
    assert_eq!(
        sent(&folder.store()),
        0,
        "SQLite reads nothing behind the damage"
    );
    let kept = copies(&folder);
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].name.as_str(), kept[0].kind),
        (name.as_str(), KeptKind::WriteAheadLog)
    );
    let copy = folder
        .0
        .join("store/damaged-store")
        .join(name)
        .join("store.db-wal");
    assert!(std::fs::read(&copy).unwrap() == damaged);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let folder = copy.parent().unwrap();
        for file in std::fs::read_dir(folder).unwrap() {
            assert_eq!(mode(&file.unwrap().path()), 0o600);
        }
        assert_eq!(mode(folder), 0o700);
    }
}

#[test]
fn an_open_that_isnt_asked_doesnt_look() {
    let folder = with_a_loss(2);
    let before = bytes_read();
    let store = open_sqlite(&descriptor(&folder.store())).unwrap();
    assert_eq!(bytes_read(), before, "an ordinary open has read a file");
    assert_eq!(store.lost_commits(), None);
    drop(store);
    let mut left: Vec<_> = std::fs::read_dir(folder.0.join("store"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.ends_with(".lease"))
        .collect();
    left.sort();
    assert_eq!(left, ["store.db"]);
}

#[test]
fn a_loss_is_kept_once_and_reported_until_it_is_acknowledged() {
    let (folder, _) = with_a_loss_in_the_middle(3);
    let descriptor = descriptor(&folder.store());
    let mut names = Vec::new();
    // The store is killed again and again. It writes in between, over the damaged
    // entry and what follows it, so another of the lost commits shows the loss.
    for nth in 0..4 {
        let store = look(&folder);
        names.push(store.lost_commits().unwrap().name.clone().unwrap());
        assert_eq!(copies(&folder).len(), 1);
        if nth > 0 {
            store
                .with_conn(|conn| {
                    conn.execute("UPDATE sent SET at = at + 1 WHERE id = 1", [])
                        .map(drop)
                })
                .unwrap();
        }
        kill(store, &folder);
    }
    assert!(look_at_wal(&folder.store()).unwrap().is_some());
    // An open that doesn't look, or an older version, writes the log into the
    // database when it closes. Then only the record in `damaged-store/` tells of
    // the loss.
    drop(open_sqlite(&descriptor).unwrap());
    assert!(!wal(&folder).exists());
    let store = look(&folder);
    names.push(store.lost_commits().unwrap().name.clone().unwrap());
    drop(store);
    assert_eq!(copies(&folder).len(), 1);
    names.dedup();
    let [name] = names.as_slice() else {
        panic!("{names:?}");
    };

    // A repair counts it, too.
    let RepairEnd::NotRepairable(refused) = repair(&folder.store()) else {
        panic!("a promise can be missing");
    };
    assert_eq!(refused.code, refusal::COMMITS_LOST);

    assert!(!acknowledge_lost_commits(&descriptor, "20200101T000000Z-wal").unwrap());
    assert!(acknowledge_lost_commits(&descriptor, name).unwrap());
    assert!(acknowledge_lost_commits(&descriptor, name).unwrap());
    let store = look(&folder);
    assert_eq!(store.lost_commits(), None);
    drop(store);
    assert_eq!(copies(&folder).len(), 1);
    assert_eq!(repair(&folder.store()), RepairEnd::NotDamaged);
}

#[test]
fn an_acknowledged_loss_stays_so_and_a_new_one_is_reported() {
    let (folder, damaged) = with_a_loss_in_the_middle(4);
    let descriptor = descriptor(&folder.store());
    let store = look(&folder);
    let first = store.lost_commits().unwrap().name.clone().unwrap();
    kill(store, &folder);
    assert!(acknowledge_lost_commits(&descriptor, &first).unwrap());

    // The bytes that show the loss are still in the log.
    assert!(look_at_wal(&folder.store()).unwrap().is_some());
    let store = look(&folder);
    assert_eq!(store.lost_commits(), None);
    // Three new commits in the same round, and damage in the first of them.
    store
        .with_conn(|conn| {
            for id in [900_011, 900_013, 900_015] {
                conn.execute("INSERT INTO sent VALUES (?1, 'new', 1)", [id])?;
            }
            Ok(())
        })
        .unwrap();
    kill(store, &folder);
    let entries = wal_entries(&folder.store()).unwrap();
    damage_wal(
        &folder.store(),
        entries[damaged].content.clone(),
        &mut Random::new(5),
    )
    .unwrap();
    let store = look(&folder);
    let second = store.lost_commits().unwrap().name.clone().unwrap();
    assert_ne!(first, second);
    drop(store);
    assert_eq!(copies(&folder).len(), 2);
}

#[test]
fn deleting_the_copy_isnt_acknowledging_the_loss() {
    let folder = with_a_loss(6);
    let descriptor = descriptor(&folder.store());
    let store = look(&folder);
    let lost = store.lost_commits().unwrap().clone();
    let name = lost.name.clone().unwrap();
    kill(store, &folder);
    assert!(delete_damaged_copy(&descriptor, &name).unwrap());
    assert_eq!(copies(&folder), []);
    let store = look(&folder);
    assert_eq!(
        store.lost_commits(),
        Some(&lost_without_copy(&lost)),
        "the same loss, without its copy"
    );
    kill(store, &folder);
    assert_eq!(copies(&folder), []);

    // Once the loss is acknowledged and nothing in the log shows it, its record
    // goes.
    assert!(acknowledge_lost_commits(&descriptor, &name).unwrap());
    let store = look(&folder);
    assert_eq!(store.lost_commits(), None);
    drop(store);
    assert_eq!(look(&folder).lost_commits(), None);
    assert!(!folder.0.join("store/damaged-store").exists());
}

fn lost_without_copy(lost: &LostCommits) -> LostCommits {
    let mut lost = lost.clone();
    lost.kept = false;
    lost
}

#[test]
fn a_program_can_stay_off_when_commits_are_lost() {
    let folder = with_a_loss(7);
    let files = || {
        (
            std::fs::read(folder.store()).unwrap(),
            std::fs::read(wal(&folder)).unwrap(),
        )
    };
    let before = files();
    let descriptor = descriptor(&folder.store());
    let open = || SqliteOpener::new(&descriptor).refuse_lost_commits().open();
    let mut names = Vec::new();
    for _ in 0..2 {
        let error = open().map(drop).unwrap_err();
        assert_eq!(error.cause("sample").code, "database_damaged");
        let StoreError::LostCommits(lost) = error else {
            panic!("{error:?}");
        };
        names.push(lost.name.unwrap());
        assert!(before == files(), "a refused open has changed the files");
    }
    assert_eq!(copies(&folder).len(), 1);
    assert_eq!(names[0], names[1]);
    // The person goes on without them.
    assert!(acknowledge_lost_commits(&descriptor, &names[0]).unwrap());
    let store = open().unwrap();
    assert_eq!(store.lost_commits(), None);
}

#[test]
fn the_end_of_an_interrupted_write_is_ordinary() {
    // The last transaction as a power cut can leave it: its commit is there and
    // an entry before it isn't.
    for part in ["content", "header"] {
        let (folder, entries) = with_commits();
        let commits = commits(&entries);
        assert!(commits[1] - commits[0] > 2);
        let bytes = std::fs::read(wal(&folder)).unwrap();
        let end = entries[commits[1]].content.end as usize;
        std::fs::write(wal(&folder), &bytes[..end]).unwrap();
        let entry = &entries[commits[0] + 1];
        let range = if part == "content" {
            &entry.content
        } else {
            &entry.header
        };
        damage_wal(&folder.store(), range.clone(), &mut Random::new(3)).unwrap();
        let store = look(&folder);
        assert_eq!(store.lost_commits(), None, "{part}");
        drop(store);
        assert_eq!(sent(&folder.store()), 1);
    }
    // And one that ends in the middle of an entry.
    let (folder, _) = with_commits();
    let bytes = std::fs::read(wal(&folder)).unwrap();
    std::fs::write(wal(&folder), &bytes[..bytes.len() - 100]).unwrap();
    let store = look(&folder);
    assert_eq!(store.lost_commits(), None);
}

#[test]
fn what_a_rolled_back_transaction_left_isnt_a_loss() {
    let folder = fresh();
    leave_wal(&folder.store(), |conn| {
        conn.execute("INSERT INTO sent VALUES (900001, 'one', 1)", [])?;
        // Too large for the cache, so its pages are written before it ends.
        conn.pragma_update(None, "cache_size", 5)?;
        conn.execute_batch(
            "BEGIN; UPDATE chats SET title = title || '!'; UPDATE jobs SET done = 7; ROLLBACK;",
        )?;
        conn.execute("INSERT INTO sent VALUES (900003, 'two', 1)", [])
            .map(drop)
    })
    .unwrap();
    let entries = wal_entries(&folder.store()).unwrap();
    let last = *commits(&entries).last().unwrap();
    assert!(
        entries.len() > last + 3,
        "the test needs leftovers behind the last commit"
    );
    let store = look(&folder);
    assert_eq!(store.lost_commits(), None);
    drop(store);
    assert_eq!(sent(&folder.store()), 2);
}

#[test]
fn what_two_torn_transactions_left_isnt_a_loss() {
    let (folder, entries) = with_commits();
    let commits = commits(&entries);
    // The second transaction is torn, and the store goes on behind the first.
    let bytes = std::fs::read(wal(&folder)).unwrap();
    std::fs::write(
        wal(&folder),
        &bytes[..entries[commits[1]].content.end as usize],
    )
    .unwrap();
    let tear = |nth: usize| {
        let content = entries[nth].content.clone();
        damage_wal(&folder.store(), content, &mut Random::new(8)).unwrap();
    };
    tear(commits[0] + 1);
    leave_wal(&folder.store(), |conn| {
        conn.execute("INSERT INTO sent VALUES (900005, 'next', 1)", [])
            .map(drop)
    })
    .unwrap();
    // That one is torn, too. Its commit is there, and behind it the commit of
    // the one before.
    let now = wal_entries(&folder.store()).unwrap();
    assert!(now[commits[0] + 1].commits && now[commits[1]].commits);
    tear(commits[0] + 1);
    assert_eq!(look(&folder).lost_commits(), None);
}

#[test]
fn damage_in_any_part_of_an_entry_is_noticed() {
    // One checksum: the entries behind it don't continue the stored one.
    let (folder, entries) = with_commits();
    let commits = commits(&entries);
    let last_but_one = entries[commits[1]].header.clone();
    let stored = last_but_one.end - 8..last_but_one.end;
    damage_wal(&folder.store(), stored, &mut Random::new(9)).unwrap();
    assert!(look(&folder).lost_commits().is_some());

    // The whole header of the file, and with it the page size.
    let (folder, _) = with_commits();
    let mut bytes = std::fs::read(wal(&folder)).unwrap();
    bytes[..4096].fill(0);
    std::fs::write(wal(&folder), bytes).unwrap();
    let store = look(&folder);
    assert!(store.lost_commits().unwrap().detail.contains("header"));
    drop(store);

    let (folder, _) = with_commits();
    damage_wal(&folder.store(), 8..12, &mut Random::new(10)).unwrap();
    let store = look(&folder);
    assert!(store.lost_commits().unwrap().detail.contains("header"));
    drop(store);

    // Space that was reserved and never written.
    let folder = fresh();
    std::fs::write(wal(&folder), vec![0; 3 << 20]).unwrap();
    assert_eq!(look(&folder).lost_commits(), None);
}

#[test]
fn a_large_leftover_of_an_earlier_round_is_hardly_read() {
    let folder = fresh();
    leave_wal(&folder.store(), |conn| {
        conn.execute_batch("CREATE TABLE much (x BLOB)")?;
        for _ in 0..20 {
            conn.execute("INSERT INTO much VALUES (randomblob(1000000))", [])?;
        }
        // Everything is in the main file now, and the next commit begins again at
        // the start of the log.
        conn.query_row("PRAGMA wal_checkpoint(RESTART)", [], |_| Ok(()))?;
        conn.execute("INSERT INTO sent VALUES (900001, 'one', 1)", [])
            .map(drop)
    })
    .unwrap();
    assert!(std::fs::metadata(wal(&folder)).unwrap().len() > 20_000_000);
    let before = bytes_read();
    assert_eq!(look_at_wal(&folder.store()).unwrap(), None);
    let read = bytes_read() - before;
    assert!(read < 1_500_000, "{read}");
}

#[test]
fn a_log_that_cant_be_kept_doesnt_keep_the_store_closed() {
    let folder = with_a_loss(11);
    std::fs::write(folder.0.join("store/damaged-store"), "in the way").unwrap();
    let damaged = std::fs::read(wal(&folder)).unwrap();
    for _ in 0..2 {
        let store = look(&folder);
        let lost = store.lost_commits().unwrap();
        assert_eq!((&lost.name, lost.kept), (&None, false));
        // Nothing else shows the loss, so closing leaves the log.
        drop(store);
        assert!(std::fs::read(wal(&folder)).unwrap()[..damaged.len()] == damaged);
    }
}

#[test]
fn a_repair_ends_when_commits_are_lost() {
    let (folder, entries) = with_commits();
    damage_wal(
        &folder.store(),
        entries[0].content.clone(),
        &mut Random::new(6),
    )
    .unwrap();
    let (end, wrong) = repair_and_compare(&folder.store(), healthy());
    assert_eq!(wrong, [""; 0]);
    let RepairEnd::NotRepairable(refused) = end else {
        panic!("{end:?}");
    };
    assert_eq!(refused.code, refusal::COMMITS_LOST);
}

#[test]
fn a_repair_ends_when_commits_may_be_lost() {
    // The commit of the second transaction is damaged in its header. The third
    // one follows whole, but nothing says any more that it is another one.
    let (folder, entries) = with_commits();
    let second = commits(&entries)[1];
    damage_wal(
        &folder.store(),
        entries[second].header.clone(),
        &mut Random::new(13),
    )
    .unwrap();
    let store = look(&folder);
    assert_eq!(store.lost_commits(), None, "an open lets it pass");
    kill(store, &folder);
    let (end, wrong) = repair_and_compare(&folder.store(), healthy());
    assert_eq!(wrong, [""; 0]);
    let RepairEnd::NotRepairable(refused) = end else {
        panic!("{end:?}");
    };
    assert_eq!(refused.code, refusal::COMMITS_LOST);

    // The disk can't read the last transaction.
    let (folder, entries) = with_commits();
    make_unreadable(&wal(&folder), entries.last().unwrap().header.clone());
    let RepairEnd::NotRepairable(refused) = repair(&folder.store()) else {
        panic!("a promise can be missing");
    };
    assert_eq!(refused.code, refusal::COMMITS_LOST);
}

#[test]
fn a_repair_with_a_torn_log_goes_on_without_its_end() {
    let folder = fresh();
    let mut damager = Damager::new(&folder.store(), 7).unwrap();
    let page = damager.any_page_of("tasks", PageUse::Leaf).unwrap();
    leave_wal(&folder.store(), |conn| {
        conn.execute("INSERT INTO sent VALUES (900001, 'one', 1)", [])?;
        conn.execute("INSERT INTO sent VALUES (900003, 'two', 1)", [])
            .map(drop)
    })
    .unwrap();
    damager.zeros(page).unwrap();
    let entries = wal_entries(&folder.store()).unwrap();
    let last = entries.last().unwrap().content.clone();
    damage_wal(&folder.store(), last, &mut Random::new(7)).unwrap();
    let end = repair(&folder.store());
    assert!(matches!(end, RepairEnd::Repaired(_)), "{end:?}");
    assert_eq!(sent(&folder.store()), 1);
}

#[test]
fn only_an_open_that_finds_damage_leaves_the_log() {
    let open_with = |owner_is_damaged: bool, namespace: &str| {
        let folder = fresh();
        let mut damager = Damager::new(&folder.store(), 8).unwrap();
        let page = damager
            .any_page_of("cortexkit_owner", PageUse::Leaf)
            .unwrap();
        leave_wal(&folder.store(), |conn| {
            for nth in [900_001, 900_003, 900_005] {
                conn.execute("INSERT INTO sent VALUES (?1, 'x', 1)", [nth])?;
            }
            Ok(())
        })
        .unwrap();
        if owner_is_damaged {
            damager.noise(page).unwrap();
        }
        let entries = wal_entries(&folder.store()).unwrap();
        damage_wal(
            &folder.store(),
            entries[0].content.clone(),
            &mut Random::new(8),
        )
        .unwrap();
        let mut descriptor = descriptor(&folder.store());
        descriptor.storage_namespace = namespace.into();
        let files = || {
            (
                std::fs::read(folder.store()).unwrap(),
                std::fs::read(wal(&folder)).ok(),
            )
        };
        let before = files();
        let error = open_sqlite(&descriptor).map(drop).unwrap_err();
        let kept = before == files();
        (folder, error, kept)
    };
    let (folder, error, kept) = open_with(true, "default");
    assert!(error.is_damaged(), "{error:?}");
    assert!(kept, "an open that found damage has changed the files");
    // So the repair sees that commits are lost.
    let RepairEnd::NotRepairable(refused) = repair(&folder.store()) else {
        panic!("a promise can be missing");
    };
    assert_eq!(refused.code, refusal::COMMITS_LOST);

    let (folder, error, _) = open_with(false, "other");
    assert!(
        matches!(error, StoreError::OwnershipMismatch { .. }),
        "{error:?}"
    );
    assert!(
        !wal(&folder).exists(),
        "any other failed open closes as SQLite always does"
    );
}

#[test]
fn an_expired_log_leaves_the_loss_unacknowledged() {
    let folder = with_a_loss(12);
    let descriptor = descriptor(&folder.store());
    drop(look(&folder));
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(31 * 24 * 60 * 60);
    assert_eq!(
        delete_expired_damaged_copies(&descriptor, later).unwrap(),
        1
    );
    let store = look(&folder);
    let lost = store.lost_commits().unwrap();
    assert!(lost.name.is_some() && !lost.kept);
}

/// Measures what the look at the `-wal` costs an open. Run it alone and with
/// `--release`.
#[test]
#[ignore = "a measurement"]
fn how_long_the_look_takes() {
    for (megabytes, leftover) in [(4, false), (200, false), (200, true)] {
        let folder = fresh();
        leave_wal(&folder.store(), |conn| {
            conn.execute_batch("CREATE TABLE much (x BLOB)")?;
            for _ in 0..megabytes {
                conn.execute("INSERT INTO much VALUES (randomblob(1000000))", [])?;
            }
            if leftover {
                conn.query_row("PRAGMA wal_checkpoint(RESTART)", [], |_| Ok(()))?;
                conn.execute("INSERT INTO sent VALUES (900001, 'one', 1)", [])?;
            }
            Ok(())
        })
        .unwrap();
        let size = std::fs::metadata(wal(&folder)).unwrap().len();
        for _ in 0..3 {
            let begun = std::time::Instant::now();
            let lost = look_at_wal(&folder.store()).unwrap();
            println!(
                "{size} bytes, an earlier round: {leftover}: {:?}, lost: {lost:?}",
                begun.elapsed()
            );
        }
        let begun = std::time::Instant::now();
        let conn = Connection::open(folder.store()).unwrap();
        let _: i64 = conn
            .query_row("SELECT count(*) FROM chats", [], |row| row.get(0))
            .unwrap();
        println!("SQLite's own first read: {:?}", begun.elapsed());
    }
}
