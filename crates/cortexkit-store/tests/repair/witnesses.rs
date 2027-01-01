//! What counts as proof that a table is whole, and what is put back of one whose
//! inner page is lost. Most of these need two kinds of damage at once, such as a
//! bad page and a write that never reached the disk.

use cortexkit_store::{
    acknowledge_lost_commits, kept_damaged_copies,
    repair::{
        kit::{leave_wal, wal_entries, Contents, Damager, PageUse, Row},
        refusal, Missing, RepairEnd, Repaired, Settled,
        TableKind::{Judged, Promise, Rebuilt},
    },
};
use rusqlite::{types::Value, Connection};

use crate::{
    rules::{
        count, disputed, leak, lose, made, numbers, refused, repaired, root, run, undo_pages, Few,
    },
    sample::{descriptor, fresh, repair, Folder},
};

/// A table with this many rows and whatever else `more` makes.
fn with_rows(columns: &str, rows: u32, more: &str) -> Folder {
    made(leak(format!(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, {columns});
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows})
         INSERT INTO things SELECT i, printf('code-%05d', i), 'a note of some length' FROM n;
         {more}"
    )))
}

const COLUMNS: &str = "code TEXT NOT NULL, note TEXT";

fn missing(report: &Repaired) -> &Missing {
    assert_eq!(report.missing.len(), 1, "{report:?}");
    &report.missing[0]
}

fn has_room_for(missing: &Missing, row: i64) -> bool {
    missing.ranges.iter().any(|range| range.contains(row))
}

fn pages_of(folder: &Folder, owner: &str) -> Vec<u32> {
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let pages = damager.pages.iter().filter(|page| page.owner == owner);
    pages.map(|page| page.page).collect()
}

fn zero(folder: &Folder, page: u32) {
    let damager = Damager::new(&folder.store(), 1).unwrap();
    damager.zeros(page).unwrap();
}

#[test]
fn a_row_that_only_a_partial_index_knows_opens_the_ranges() {
    // One page is unreadable. Another is old: the disk lost its last write, and
    // only a partial index has one of the rows on it.
    let folder = with_rows(
        COLUMNS,
        1000,
        "CREATE INDEX some ON things (code) WHERE code = 'code-01003';",
    );
    let leaves = pages_of(&folder, "things");
    let before = leaves.len();
    let last = *leaves.last().unwrap();
    undo_pages(
        &folder,
        &[last],
        "WITH RECURSIVE n(i) AS (SELECT 1001 UNION ALL SELECT i + 1 FROM n WHERE i < 1005)
         INSERT INTO things SELECT i, printf('code-%05d', i), 'a note of some length' FROM n;",
    );
    assert_eq!(
        pages_of(&folder, "things").len(),
        before,
        "the test needs room on the page"
    );
    assert_eq!(count(&folder.store(), "things"), 1000);
    zero(&folder, leaves[3]);
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let missing = missing(&report);
    assert_eq!(numbers(missing), [1003]);
    assert!(!missing.exact);
    for row in 1001..=1005 {
        assert!(has_room_for(missing, row), "row {row}: {missing:?}");
    }
}

#[test]
fn an_index_that_is_older_than_a_page_doesnt_prove_what_is_missing() {
    let folder = with_rows(COLUMNS, 2000, "CREATE INDEX by_code ON things (code);");
    let index = pages_of(&folder, "by_code");
    undo_pages(
        &folder,
        &index,
        "WITH RECURSIVE n(i) AS (SELECT 2001 UNION ALL SELECT i + 1 FROM n WHERE i < 2006)
         INSERT INTO things SELECT i, printf('code-%05d', i), 'a note of some length' FROM n;",
    );
    zero(&folder, root(&folder, "things"));
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let missing = missing(&report);
    let gone = 2006 - count(&folder.store(), "things");
    assert!(gone > 0 && gone < 300, "{gone}");
    assert!(!missing.exact, "the index doesn't know the newest rows");
    assert!(missing.left_out >= 6, "{}", missing.left_out);
    for row in 2001..=2006 {
        assert!(has_room_for(missing, row), "row {row}");
    }
}

/// The disk lost the write of the root page when the rows got longer. The old root
/// is a whole table with all the numbers and the old values.
fn with_an_old_root(more: &str) -> Folder {
    let folder = made(leak(format!(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, state TEXT NOT NULL);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50)
         INSERT INTO things SELECT i, 'waiting' FROM n; {more}"
    )));
    let page = root(&folder, "things");
    undo_pages(
        &folder,
        &[page],
        "UPDATE things SET state = 'done ' || hex(zeroblob(200))",
    );
    assert_eq!(count(&folder.store(), "things WHERE state = 'waiting'"), 50);
    folder
}

#[test]
fn a_page_with_the_same_numbers_and_newer_values_isnt_harmless() {
    for index in ["", "CREATE UNIQUE INDEX by_id ON things (id);"] {
        let folder = with_an_old_root(index);
        let end = run(&folder, &Few::new(&[("things", Promise)]));
        assert_eq!(refused(end).0, refusal::PROMISE_IN_DOUBT, "{index}");

        let folder = with_an_old_root(index);
        let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
        let missing = missing(&report);
        assert_eq!(disputed(missing), (1..=50).collect::<Vec<_>>());
        for row in &missing.disputed {
            let state = |columns: &[(String, Value)]| match &columns[1].1 {
                Value::Text(text) => text.clone(),
                other => panic!("{other:?}"),
            };
            assert_eq!(state(&row.table), "waiting");
            let newer = row.unreferenced.as_ref().unwrap();
            assert!(state(newer).starts_with("done 00"), "{newer:?}");
        }
        assert_eq!(count(&folder.store(), "things"), 50);
    }
}

/// Every row can be read and the numbers follow each other, but the page's own
/// account of its bytes is wrong.
fn with_a_wrong_account(more: &str) -> Folder {
    let folder = with_rows(COLUMNS, 1000, more);
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let page = damager.pages_of("things", PageUse::Leaf)[2];
    let mut content = damager.read(page).unwrap();
    content[7] += 3;
    damager.write(page, &content).unwrap();
    folder
}

#[test]
fn a_promise_with_a_broken_page_ends_the_repair() {
    for index in ["", "CREATE INDEX by_code ON things (code);"] {
        let folder = with_a_wrong_account(index);
        let end = run(&folder, &Few::new(&[("things", Promise)]));
        assert_eq!(refused(end).0, refusal::PROMISE_IN_DOUBT, "{index}");

        let folder = with_a_wrong_account(index);
        let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
        let missing = missing(&report);
        assert!(missing.disputed.iter().all(|row| row.on_damaged_page));
        let on_page = missing.disputed.len();
        assert!((20..400).contains(&on_page), "{on_page}");
        assert_eq!(count(&folder.store(), "things"), 1000);
    }
}

/// An old inner page still leads to leaves that were given up, and a number in the
/// list of free pages is wrong. The other numbers in it still tell.
#[test]
fn one_wrong_number_in_the_list_of_free_pages_doesnt_hide_the_others() {
    let folder = with_rows(
        COLUMNS,
        2000,
        "CREATE TABLE gone AS SELECT * FROM things; DROP TABLE gone;",
    );
    let inner = root(&folder, "things");
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let leaves = damager.pages_of("things", PageUse::Leaf);
    let old: Vec<_> = leaves
        .iter()
        .chain([&inner])
        .map(|page| (*page, damager.read(*page).unwrap()))
        .collect();
    Connection::open(folder.store())
        .unwrap()
        .execute_batch("DELETE FROM things WHERE id BETWEEN 300 AND 1500")
        .unwrap();
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let still = damager.pages_of("things", PageUse::Leaf);
    let number = |page: &[u8], at: usize| {
        u32::from_be_bytes([page[at], page[at + 1], page[at + 2], page[at + 3]])
    };
    let trunk = number(&damager.read(1).unwrap(), 32);
    let mut list = damager.read(trunk).unwrap();
    let listed = number(&list, 4) as usize;
    let mut freed = 0;
    let mut wrong = false;
    for nth in 0..listed {
        let page = number(&list, 8 + 4 * nth);
        if leaves.contains(&page) {
            freed += 1;
        } else if !wrong {
            list[8 + 4 * nth..12 + 4 * nth].copy_from_slice(&u32::MAX.to_be_bytes());
            wrong = true;
        }
    }
    assert!(wrong && freed >= 3, "{freed}");
    damager.write(trunk, &list).unwrap();
    for (page, content) in old {
        // What was given up keeps its content, and the inner page is the old one.
        if page == inner || (page != trunk && !still.contains(&page)) {
            damager.write(page, &content).unwrap();
        }
    }
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let back = count(&folder.store(), "things WHERE id BETWEEN 500 AND 1300");
    assert_eq!(back, 0, "deleted rows have come back: {report:?}");
    assert!(has_room_for(missing(&report), 700));
}

/// Three commits, the second of which says no longer that it is one.
fn with_an_unmarked_commit() -> Folder {
    let folder = fresh();
    let mut damager = Damager::new(&folder.store(), 7).unwrap();
    let page = damager.any_page_of("tasks", PageUse::Leaf).unwrap();
    leave_wal(&folder.store(), |conn| {
        for (id, target) in [(900001, "one"), (900003, "two"), (900005, "three")] {
            conn.execute("INSERT INTO sent VALUES (?1, ?2, 1)", (id, target))?;
        }
        Ok(())
    })
    .unwrap();
    damager.zeros(page).unwrap();
    let entries = wal_entries(&folder.store()).unwrap();
    let commits: Vec<_> = entries.iter().filter(|entry| entry.commits).collect();
    let wal = folder.0.join("store/store.db-wal");
    let mut log = std::fs::read(&wal).unwrap();
    let field = commits[1].header.start as usize + 4;
    log[field..field + 4].fill(0);
    std::fs::write(wal, log).unwrap();
    folder
}

#[test]
fn a_commit_that_no_longer_says_so_is_doubt_until_it_is_acknowledged() {
    let folder = with_an_unmarked_commit();
    let descriptor = descriptor(&folder.store());
    let before = std::fs::read(folder.store()).unwrap();
    for _ in 0..2 {
        let end = repair(&folder.store());
        let RepairEnd::NotRepairable(refused) = end else {
            panic!("{end:?}");
        };
        assert_eq!(refused.code, refusal::COMMITS_LOST);
        let lost = refused.lost_commits.unwrap();
        assert!(!lost.certain && lost.kept, "{lost:?}");
        // It is kept once.
        assert_eq!(kept_damaged_copies(&descriptor).unwrap().len(), 1);
        assert!(std::fs::read(folder.store()).unwrap() == before);
    }
    let name = kept_damaged_copies(&descriptor).unwrap()[0].name.clone();
    assert!(acknowledge_lost_commits(&descriptor, &name).unwrap());
    repaired(repair(&folder.store()));
    let sent = count(&folder.store(), "sent WHERE id > 900000");
    assert_eq!(sent, 1, "SQLite reads up to the damage");
}

#[test]
fn a_repair_goes_on_once_its_loss_is_acknowledged() {
    // The entry that is damaged in its header makes a doubt, and the whole
    // transactions behind it a loss.
    let folder = with_an_unmarked_commit();
    leave_wal(&folder.store(), |_| Ok(())).unwrap();
    let wal = folder.0.join("store/store.db-wal");
    let entries = wal_entries(&folder.store()).unwrap();
    let mut log = std::fs::read(&wal).unwrap();
    let first = entries[0].content.start as usize;
    log[first + 100] ^= 0xff;
    std::fs::write(&wal, log).unwrap();
    let descriptor = descriptor(&folder.store());
    let mut asked = 0;
    loop {
        match repair(&folder.store()) {
            RepairEnd::NotRepairable(refused) => {
                let name = refused.lost_commits.unwrap().name.unwrap();
                assert!(acknowledge_lost_commits(&descriptor, &name).unwrap());
            }
            end => {
                repaired(end);
                break;
            }
        }
        asked += 1;
        assert!(asked < 2, "the same log is asked about again");
    }
    assert_eq!(asked, 1);
}

#[test]
fn a_search_table_that_was_emptied_is_empty_after_settling() {
    for (kind, count_of) in [
        ("fts5(body)", "search"),
        ("fts5(body, content='')", "search WHERE search MATCH 'note'"),
    ] {
        let folder = with_rows(
            COLUMNS,
            1000,
            &format!(
                "CREATE VIRTUAL TABLE search USING {kind};
                 INSERT INTO search (rowid, body) SELECT id, note FROM things;
                 CREATE TRIGGER found AFTER UPDATE ON things BEGIN
                     INSERT INTO search (rowid, body) VALUES (new.id + 5000, new.note);
                 END;"
            ),
        );
        lose(&folder, "search_data");
        if count_of == "search" {
            lose(&folder, "search_content");
        }
        lose(&folder, "things");
        let mut rules = Few::new(&[("things", Judged), ("search", Rebuilt)]);
        rules.settle = |tx, _| {
            tx.execute("UPDATE things SET note = 'a note' WHERE id > 990", [])
                .unwrap();
            Ok(Settled::default())
        };
        let report = repaired(run(&folder, &rules));
        assert_eq!(report.emptied, ["search"], "{kind}");
        assert_eq!(count(&folder.store(), count_of), 0, "{kind}");
    }
}

#[test]
fn a_file_that_was_cut_and_closed_is_repaired() {
    let folder = with_rows(COLUMNS, 2000, "");
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let last = damager.pages.iter().map(|page| page.page).max().unwrap();
    assert!(pages_of(&folder, "things").contains(&last));
    damager.cut(last - 1).unwrap();
    assert!(!folder.0.join("store/store.db-wal").exists());
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    assert!(has_room_for(missing(&report), 2000));
    assert!(count(&folder.store(), "things") > 1500);
}

const UNIQUE: &str = "code TEXT NOT NULL UNIQUE, note TEXT";

/// With [`UNIQUE`], the indexes hold every column between them.
const NOTES: &str = "CREATE INDEX by_note ON things (note);";

#[test]
fn leaves_below_a_lost_inner_page_come_back_when_indexes_hold_all_of_their_rows() {
    for kind in [Judged, Rebuilt, Promise] {
        let folder = with_rows(UNIQUE, 3000, NOTES);
        let healthy = all_rows(&folder);
        zero(&folder, root(&folder, "things"));
        let report = repaired(run(&folder, &Few::new(&[("things", kind)])));
        assert_eq!(report.missing, [], "{kind:?}");
        assert_eq!(report.emptied, [""; 0]);
        assert!(all_rows(&folder) == healthy, "{kind:?}");
    }
    // One of the leaves is lost as well. Its rows are missing, and only they.
    let folder = with_rows(UNIQUE, 3000, NOTES);
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let leaf = damager.pages_of("things", PageUse::Leaf)[4];
    damager.zeros(root(&folder, "things")).unwrap();
    damager.zeros(leaf).unwrap();
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let missing = missing(&report);
    assert!(missing.exact && missing.left_out == 0, "{missing:?}");
    assert_eq!(
        missing.rows.len() as i64,
        3000 - count(&folder.store(), "things")
    );
}

/// The index names every row, and nothing says whether the notes are the newest.
#[test]
fn a_column_that_no_index_holds_leaves_the_rows_unconfirmed() {
    let damaged = || {
        let folder = with_rows(UNIQUE, 3000, "");
        zero(&folder, root(&folder, "things"));
        folder
    };
    let folder = damaged();
    let healthy = all_rows(&with_rows(UNIQUE, 3000, ""));
    let mut rules = Few::new(&[("things", Judged)]);
    rules.settle = |_, missing| {
        let unconfirmed = missing[0].unconfirmed.as_ref().unwrap();
        let columns = unconfirmed.columns.clone();
        Ok(Settled::new(Vec::new(), columns))
    };
    let report = repaired(run(&folder, &rules));
    let missing = missing(&report);
    let unconfirmed = missing.unconfirmed.as_ref().unwrap();
    assert_eq!(unconfirmed.columns, ["note"]);
    let [range] = unconfirmed.ranges[..] else {
        panic!("{unconfirmed:?}");
    };
    assert_eq!((range.first, range.last), (Some(1), Some(3000)));
    assert!(!missing.exact && missing.rows.is_empty() && missing.ranges.is_empty());
    assert_eq!(report.settled.unwrap().kept, ["note"]);
    assert_eq!(report.put_back[0].rows, 3000);
    assert!(all_rows(&folder) == healthy);

    // Nobody decides about single rows of these two.
    let folder = damaged();
    let end = run(&folder, &Few::new(&[("things", Promise)]));
    assert_eq!(refused(end).0, refusal::PROMISE_IN_DOUBT);
    let folder = damaged();
    let report = repaired(run(&folder, &Few::new(&[("things", Rebuilt)])));
    assert_eq!(report.emptied, ["things"]);
    assert_eq!(report.put_back, []);
}

/// The number at this place of a page.
fn number(page: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([page[at], page[at + 1], page[at + 2], page[at + 3]])
}

/// What the disk has kept of the list of free pages.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FreeList {
    /// Its first page is destroyed.
    Lost,
    /// It is whole, and the page in question isn't in it.
    Whole,
}

/// Write something to a page that no tree uses, in front of the page `beside` or
/// behind it, which the list of free pages doesn't name.
fn leave_page(folder: &Folder, content: &[u8], beside: u32, in_front: bool, list: FreeList) {
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let mut first = damager.read(1).unwrap();
    let trunk = number(&first, 32);
    let mut free = damager.pages.iter().filter(|page| {
        page.usage == PageUse::Free && page.page != trunk && (page.page < beside) == in_front
    });
    let page = free.next().expect("the test needs a free page there").page;
    damager.write(page, content).unwrap();
    match list {
        FreeList::Lost => damager.zeros(trunk).unwrap(),
        FreeList::Whole => {
            first[32..40].fill(0);
            damager.write(1, &first).unwrap();
        }
    }
}

/// Free pages in front of the table and behind it.
fn between_free_pages(table: &str) -> Folder {
    let spare = "(x); INSERT INTO";
    let fill = "SELECT zeroblob(3000) FROM (SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3
                UNION ALL SELECT 4 UNION ALL SELECT 5)";
    made(leak(format!(
        "CREATE TABLE front {spare} front {fill}; {table}
         CREATE TABLE behind {spare} behind {fill}; DROP TABLE front; DROP TABLE behind;"
    )))
}

/// Rows whose bodies go on on other pages. Changing the state leaves these where
/// they are, so the old and the new version of a leaf lead to the same ones.
const LONG: &str = "
CREATE TABLE things (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE, state TEXT, body TEXT);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300)
INSERT INTO things SELECT i, printf('code-%05d', i), 'waiting',
    printf('%05d', i) || replace(hex(zeroblob(3000)), '0', 'x') FROM n;";

const SHORT: &str = "
CREATE TABLE things (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE, state TEXT);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
INSERT INTO things SELECT i, printf('code-%05d', i), 'waiting' FROM n;";

const DONE: &str = "UPDATE things SET state = 'is done'";

#[test]
fn of_two_versions_of_a_leaf_with_long_values_neither_is_put_back() {
    for list in [FreeList::Lost, FreeList::Whole] {
        for in_front in [true, false] {
            let folder = between_free_pages(LONG);
            let damager = Damager::new(&folder.store(), 1).unwrap();
            let leaf = damager.pages_of("things", PageUse::Leaf)[3];
            let old = damager.read(leaf).unwrap();
            let conn = Connection::open(folder.store()).unwrap();
            conn.execute_batch(DONE).unwrap();
            drop(conn);
            leave_page(&folder, &old, leaf, in_front, list);
            zero(&folder, root(&folder, "things"));
            let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
            let name = format!("{list:?}, {in_front}");
            let waiting = count(&folder.store(), "things WHERE state = 'waiting'");
            assert_eq!(waiting, 0, "{name}: old values are back without a word");
            let missing = missing(&report);
            assert!(missing.left_out > 0, "{name}");
            // When nothing is back, the index names every row that is missing.
            assert_eq!(missing.exact, list == FreeList::Lost, "{name}");
            // The other leaves are back as long as nothing else can lie around.
            let back = count(&folder.store(), "things");
            assert_eq!(back > 0, list == FreeList::Whole, "{name}: {back}");
        }
    }
}

/// The newer version can't be put back, because one of its rows can't be read. That
/// doesn't make the old one right.
#[test]
fn a_leaf_isnt_put_back_beside_a_damaged_one_with_the_same_numbers() {
    let folder = between_free_pages(SHORT);
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let leaf = damager.pages_of("things", PageUse::Leaf)[3];
    let old = damager.read(leaf).unwrap();
    let conn = Connection::open(folder.store()).unwrap();
    conn.execute_batch(DONE).unwrap();
    drop(conn);
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let mut new = damager.read(leaf).unwrap();
    let at = new.windows(5).position(|bytes| bytes == b"code-").unwrap();
    // The type of this text in the row's header becomes one that doesn't exist.
    new[at - 2] = 10;
    damager.write(leaf, &new).unwrap();
    leave_page(&folder, &old, leaf, true, FreeList::Whole);
    zero(&folder, root(&folder, "things"));
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let waiting = count(&folder.store(), "things WHERE state = 'waiting'");
    assert_eq!(waiting, 0, "old values are back without a word");
    assert!(count(&folder.store(), "things") > 1000);
    assert!(missing(&report).left_out > 0);
}

/// The table has lost one leaf, and another is old: the disk lost its last write.
/// The newer version lies where nothing refers to it.
#[test]
fn a_newer_version_of_rows_is_told_beside_a_gap_of_the_same_table() {
    let folder = between_free_pages(
        "CREATE TABLE things (k TEXT PRIMARY KEY, n INTEGER, state TEXT) WITHOUT ROWID;
         CREATE INDEX by_n ON things (n);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
         INSERT INTO things SELECT printf('code-%05d', i), i, 'waiting' FROM n;",
    );
    let leaves = Damager::new(&folder.store(), 1)
        .unwrap()
        .pages_of("things", PageUse::Leaf);
    let (gap, stale) = (leaves[2], leaves[5]);
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let old = damager.read(stale).unwrap();
    let conn = Connection::open(folder.store()).unwrap();
    conn.execute_batch(DONE).unwrap();
    drop(conn);
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let new = damager.read(stale).unwrap();
    damager.write(stale, &old).unwrap();
    leave_page(&folder, &new, stale, true, FreeList::Whole);
    zero(&folder, gap);
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let missing = missing(&report);
    let waiting = count(&folder.store(), "things WHERE state = 'waiting'");
    assert!(waiting > 20, "{waiting}");
    assert_eq!(missing.disputed.len() as i64, waiting);
    let has_newer = |columns: &Vec<(String, Value)>| {
        columns.contains(&("state".into(), Value::Text("is done".into())))
    };
    let mut disputed = missing.disputed.iter();
    assert!(disputed.all(|row| row.unreferenced.as_ref().is_some_and(has_newer)));
    assert!(!missing.exact);
}

/// A migration has made the table anew and dropped the old one, whose pages still
/// have its rows. Then the notes changed. The damage takes a leaf and everything
/// that says that the page of the dropped table is no longer in use.
#[test]
fn a_page_of_the_table_that_a_migration_dropped_isnt_put_back() {
    for list in [FreeList::Lost, FreeList::Whole] {
        let folder = with_rows(
            UNIQUE,
            3000,
            "CREATE TABLE new_things (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE, note TEXT);
             INSERT INTO new_things SELECT * FROM things;
             DROP TABLE things;
             ALTER TABLE new_things RENAME TO things;
             UPDATE things SET note = 'the newer note of it.';",
        );
        let damager = Damager::new(&folder.store(), 1).unwrap();
        let trunk = number(&damager.read(1).unwrap(), 32);
        let leaf = damager.pages_of("things", PageUse::Leaf)[4];
        damager.zeros(root(&folder, "things")).unwrap();
        damager.zeros(leaf).unwrap();
        if list == FreeList::Lost {
            damager.zeros(trunk).unwrap();
        }
        let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
        let old = count(&folder.store(), "things WHERE note LIKE 'a note%'");
        assert_eq!(
            old, 0,
            "{list:?}: old values are back: {:?}",
            report.put_back
        );
        let missing = missing(&report);
        assert_eq!(missing.exact, list == FreeList::Lost, "{list:?}");
        let back = count(&folder.store(), "things");
        match list {
            FreeList::Lost => assert_eq!(back, 0),
            FreeList::Whole => {
                assert!(back > 2500, "{back}");
                assert_eq!(missing.rows.len() as i64, 3000 - back);
                assert_eq!(missing.unconfirmed.as_ref().unwrap().columns, ["note"]);
            }
        }
    }
    // Where the indexes hold every column, they tell the old page from the new one,
    // so the list isn't needed.
    let folder = with_rows(
        UNIQUE,
        3000,
        "CREATE INDEX by_note ON things (note);
         CREATE TABLE gone (x); INSERT INTO gone VALUES (1); DROP TABLE gone;",
    );
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let trunk = number(&damager.read(1).unwrap(), 32);
    damager.zeros(trunk).unwrap();
    damager.zeros(root(&folder, "things")).unwrap();
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    assert_eq!(report.missing, []);
    assert_eq!(count(&folder.store(), "things"), 3000);
}

fn all_rows(folder: &Folder) -> Vec<(i64, String, String)> {
    let conn = Connection::open(folder.store()).unwrap();
    let mut statement = conn.prepare("SELECT * FROM things ORDER BY id").unwrap();
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)));
    rows.unwrap().collect::<Result<_, _>>().unwrap()
}

#[test]
fn leaves_that_no_full_index_confirms_are_left_out_and_counted() {
    for index in [
        "",
        "CREATE INDEX some ON things (code) WHERE id > 5;",
        "CREATE INDEX made ON things (upper(code));",
    ] {
        let folder = with_rows(COLUMNS, 3000, index);
        zero(&folder, root(&folder, "things"));
        let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
        let missing = missing(&report);
        assert_eq!(missing.left_out, 3000, "{index}");
        assert_eq!(count(&folder.store(), "things"), 0, "{index}");

        let folder = with_rows(COLUMNS, 3000, index);
        zero(&folder, root(&folder, "things"));
        let end = run(&folder, &Few::new(&[("things", Promise)]));
        assert_eq!(refused(end).0, refusal::PROMISE_MISSING, "{index}");
    }
}

#[test]
fn a_leaf_that_differs_from_the_index_in_one_row_isnt_put_back() {
    // One row was deleted and one changed after the leaf was written last.
    for later in [
        "DELETE FROM things WHERE id = 1500",
        "UPDATE things SET code = 'another' WHERE id = 1500",
    ] {
        let folder = with_rows(UNIQUE, 3000, NOTES);
        let leaves = Damager::new(&folder.store(), 1)
            .unwrap()
            .pages_of("things", PageUse::Leaf);
        undo_pages(&folder, &leaves, later);
        zero(&folder, root(&folder, "things"));
        let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
        let missing = missing(&report);
        // The index still knows the changed row, but not the deleted one: for all
        // it says, that could be newer than the index.
        assert_eq!(missing.exact, later.starts_with("UPDATE"), "{later}");
        assert_eq!(missing.unconfirmed, None, "{later}");
        assert!(missing.left_out > 1, "{later}");
        assert!(
            missing.left_out < 300,
            "only that leaf: {}",
            missing.left_out
        );
        assert!(has_room_for(missing, 1500), "{later}");
        let there = count(&folder.store(), "things WHERE id = 1500");
        assert_eq!(there, 0, "{later}");
    }
}

/// Two tables with the same columns and the same numbers. `things` lost its inner
/// page and one leaf, and a leaf of the whole `others` with the same numbers lies
/// around where nothing refers to it.
fn with_a_leaf_of_another(columns: &str, things: &str, others: &str, leaf: usize) -> Folder {
    let folder = made(leak(format!(
        "CREATE TABLE things ({columns}); {things}
         CREATE TABLE others ({columns}); {others}
         CREATE TABLE spare (x); INSERT INTO spare VALUES (1); DROP TABLE spare;"
    )));
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let free = damager.any_free();
    let content = damager.read(damager.pages_of("others", PageUse::Leaf)[leaf]);
    damager.write(free, &content.unwrap()).unwrap();
    // The list of free pages is empty now, so nothing refers to this one.
    let mut first = damager.read(1).unwrap();
    first[32..40].fill(0);
    damager.write(1, &first).unwrap();
    damager
        .zeros(damager.pages_of("things", PageUse::Leaf)[leaf])
        .unwrap();
    if let Some(inner) = damager.pages_of("things", PageUse::Inner).first() {
        damager.zeros(*inner).unwrap();
    }
    folder
}

trait AnyFree {
    fn any_free(&self) -> u32;
}

impl AnyFree for Damager {
    fn any_free(&self) -> u32 {
        let mut pages = self.pages.iter();
        pages.find(|page| page.usage == PageUse::Free).unwrap().page
    }
}

#[test]
fn a_leaf_of_another_table_isnt_put_back_because_its_numbers_agree() {
    let columns = "id INTEGER PRIMARY KEY, seq INTEGER NOT NULL UNIQUE, note TEXT";
    let fill = |table: &str| {
        format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
             INSERT INTO {table} SELECT i, i, 'a note of {table}' FROM n;"
        )
    };
    let folder = with_a_leaf_of_another(columns, &fill("things"), &fill("others"), 4);
    let rules = Few::new(&[("things", Judged), ("others", Judged)]);
    let report = repaired(run(&folder, &rules));
    let missing = missing(&report);
    assert_eq!(missing.table, "things");
    // Nothing of `things` comes back either: no text tells it from the other one.
    assert_eq!(missing.left_out, 3000);
    assert_eq!(report.put_back, []);
    assert_eq!(count(&folder.store(), "things"), 0);
    assert_eq!(count(&folder.store(), "others"), 3000);
}

#[test]
fn a_row_with_a_name_that_many_tables_have_isnt_put_back() {
    let columns = "id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, note TEXT";
    let folder = with_a_leaf_of_another(
        columns,
        "INSERT INTO things VALUES (7, 'default', 'of things');",
        "INSERT INTO others VALUES (7, 'default', 'of others');",
        0,
    );
    let rules = Few::new(&[("things", Judged), ("others", Judged)]);
    let report = repaired(run(&folder, &rules));
    assert_eq!(numbers(missing(&report)), [7]);
    assert_eq!(count(&folder.store(), "things"), 0);
    assert_eq!(report.put_back, []);
}

/// Two tables with a gap in the same place.
#[test]
fn a_leaf_that_fits_into_two_gaps_isnt_put_back() {
    let folder = with_rows(
        UNIQUE,
        3000,
        "CREATE TABLE others (id INTEGER PRIMARY KEY, a TEXT NOT NULL UNIQUE, b TEXT);
         INSERT INTO others SELECT id, 'x' || code, note FROM things;",
    );
    let inner = [root(&folder, "things"), root(&folder, "others")];
    let damager = Damager::new(&folder.store(), 1).unwrap();
    for page in inner {
        damager.zeros(page).unwrap();
    }
    let rules = Few::new(&[("things", Judged), ("others", Judged)]);
    let report = repaired(run(&folder, &rules));
    assert_eq!(report.put_back, []);
    assert_eq!(count(&folder.store(), "things"), 0);
    assert_eq!(count(&folder.store(), "others"), 0);
}

#[test]
fn leaves_of_a_table_without_row_numbers_come_back_by_their_keys() {
    let folder = made(
        "CREATE TABLE things (k TEXT COLLATE NOCASE, n INTEGER, note TEXT,
             PRIMARY KEY (k DESC, n)) WITHOUT ROWID;
         CREATE INDEX by_note ON things (note);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO things SELECT printf('%s-%04d', CASE i % 2 WHEN 0 THEN 'Key' ELSE 'key' END,
             i % 700), i, 'a note of some length' FROM n;",
    );
    zero(&folder, root(&folder, "things"));
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let missing = missing(&report);
    // Here, an inner page has rows, too. The index names them.
    let gone = 3000 - count(&folder.store(), "things");
    assert!(gone > 0 && gone < 60, "{gone}");
    assert_eq!(missing.rows.len() as i64, gone);
    assert!(missing.exact && missing.left_out == 0, "{missing:?}");

    // Without the note in an index, the rows are named from key to key.
    let conn = Connection::open(folder.store()).unwrap();
    conn.execute_batch("DROP INDEX by_note; CREATE INDEX by_n ON things (n)")
        .unwrap();
    drop(conn);
    zero(&folder, root(&folder, "things"));
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let unconfirmed = report.missing[0].unconfirmed.as_ref().unwrap();
    assert_eq!(unconfirmed.columns, ["note"]);
    assert!(unconfirmed.ranges.is_empty() && !unconfirmed.key_spans.is_empty());
    let last = unconfirmed.key_spans.last().unwrap();
    assert_eq!(last.last.len(), 2);
    assert_eq!(last.last[0].0, "k");
}

/// A digest of every column of every row, in the order of the table.
fn digest<'r>(rows: impl Iterator<Item = &'r Row>) -> (usize, u64) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    let mut count = 0;
    for row in rows {
        format!("{row:?}").hash(&mut hasher);
        count += 1;
    }
    (count, hasher.finish())
}

/// Indexes that hold every column of the sample's tables between them, except for
/// one that was added later: the rows from before don't have it.
const ALL_COLUMNS: &str = "
CREATE UNIQUE INDEX all_sent ON sent (target, at, id);
CREATE INDEX all_jobs ON jobs (done, result);
CREATE INDEX all_pages ON pages (body);
CREATE INDEX all_days ON days (n);
CREATE UNIQUE INDEX all_chats ON chats (title, made, id);
CREATE INDEX all_messages ON messages (role, body, extra);
CREATE INDEX all_tasks ON tasks (state, due);
CREATE INDEX all_labels ON labels (weight);";

/// The root page of one table of the sample after the other is lost. What comes
/// back must be what was there, in all columns.
#[test]
fn a_lost_root_costs_little_where_full_indexes_tell() {
    use crate::sample::{healthy, went_with_chat, RULES};
    for with_indexes in [false, true] {
        for rule in RULES {
            let name = rule.name;
            let folder = fresh();
            if with_indexes {
                let conn = Connection::open(folder.store()).unwrap();
                conn.execute_batch(ALL_COLUMNS).unwrap();
            }
            let damager = Damager::new(&folder.store(), 1).unwrap();
            if damager.pages_of(name, PageUse::Inner).is_empty() {
                continue;
            }
            damager.zeros(root(&folder, name)).unwrap();
            let whole = digest(healthy().rows(name));
            let end = repair(&folder.store());
            let line = format!("{name}, {with_indexes}: {} rows", whole.0);
            let RepairEnd::Repaired(report) = end else {
                let (code, table) = refused(end);
                println!("{line}; {code} {table:?}");
                // A page of `chats` could be one of `sent`, which has no index.
                assert!(!with_indexes && ["chats", "jobs", "sent"].contains(&name));
                continue;
            };
            let now = Contents::read(&folder.store()).unwrap();
            let left = digest(now.rows(name));
            let missing = report.missing.iter().find(|one| one.table == name);
            let named = missing.map_or(0, |one| one.rows.len());
            let unconfirmed = missing.and_then(|one| one.unconfirmed.as_ref());
            let columns = unconfirmed.map(|one| one.columns.clone());
            println!(
                "{line}; {} afterwards, {named} named, unconfirmed: {columns:?}, {:?}",
                left.0, report.put_back
            );
            // Whatever is there is as it was.
            let went = went_with_chat(&report);
            assert_eq!(healthy().differences(&now, &report, &went), [""; 0]);
            let is_emptied = rule.kind == Rebuilt && !with_indexes;
            assert_eq!(report.emptied.contains(&name.to_owned()), is_emptied);
            match (name, with_indexes) {
                ("tasks", true) => assert_eq!(columns.unwrap(), ["priority"]),
                _ => assert_eq!(columns.is_none(), with_indexes, "{name}"),
            }
            match name {
                _ if is_emptied => assert_eq!(left.0, 0),
                // One leaf has a single row that other tables could hold, and the
                // index has only numbers. So that one stays out and is named.
                "messages" => assert_eq!((named, missing.unwrap().left_out), (1, 1)),
                // An inner page of a table without row numbers has rows itself.
                "labels" => {
                    assert!(named > 0 && named < 10 && left.0 > 600, "{named} {left:?}");
                }
                _ => {
                    assert_eq!(left, whole, "{name}");
                    assert_eq!(report.put_back.len(), 1);
                    assert_eq!(report.put_back[0].table, name);
                    assert_eq!(report.put_back[0].rows as usize, whole.0);
                }
            }
        }
    }
}
