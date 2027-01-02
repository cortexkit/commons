//! What the rules of a program and those of the repair decide, in databases that
//! are made for one question each.

use std::{cell::Cell, path::Path};

use cortexkit_store::{
    kept_damaged_copies, open_sqlite,
    repair::{
        acknowledge_repair, check_rules, check_rules_since,
        kit::{limit_free_space, Damager, PageUse},
        refusal, repair_sqlite, Missing, RepairEnd, RepairPhase, RepairRefusal, RepairRules,
        Repaired, Settled, Steps, TableKind, TableRule,
    },
    Migration, StoreError,
};
use rusqlite::{types::Value, Connection, Transaction};

use crate::sample::{descriptor, fresh, Folder, Rules, RULES};

pub type Settle = fn(&Transaction<'_>, &[Missing]) -> Result<Settled, RepairRefusal>;

/// Rules for a few tables.
pub struct Few {
    tables: Vec<TableRule>,
    pub settle: Settle,
}

impl Few {
    pub fn new(tables: &[(&'static str, TableKind)]) -> Self {
        Self {
            tables: tables
                .iter()
                .map(|(name, kind)| TableRule { name, kind: *kind })
                .collect(),
            settle: |_, _| Ok(Settled::default()),
        }
    }
}

impl RepairRules for Few {
    fn tables(&self) -> &[TableRule] {
        &self.tables
    }

    fn settle(&self, tx: &Transaction<'_>, missing: &[Missing]) -> Result<Settled, RepairRefusal> {
        (self.settle)(tx, missing)
    }
}

pub fn made(statements: &'static str) -> Folder {
    let folder = Folder::new();
    let store = open_sqlite(&descriptor(&folder.store())).unwrap();
    store
        .migrate(
            "few",
            &[Migration {
                version: 1,
                statements,
            }],
        )
        .unwrap();
    drop(store);
    folder
}

pub fn run(folder: &Folder, rules: &dyn RepairRules) -> RepairEnd {
    let descriptor = descriptor(&folder.store());
    let end = repair_sqlite(&descriptor, rules, &mut |_| {}).unwrap();
    if let RepairEnd::Repaired(report) = &end {
        assert!(acknowledge_repair(&descriptor, &report.kept.name).unwrap());
    }
    end
}

pub fn refused(end: RepairEnd) -> (String, Option<String>) {
    match end {
        RepairEnd::NotRepairable(refusal) => (refusal.code.into_owned(), refusal.table),
        other => panic!("{other:?}"),
    }
}

pub fn repaired(end: RepairEnd) -> Repaired {
    match end {
        RepairEnd::Repaired(report) => report,
        other => panic!("{other:?}"),
    }
}

pub fn count(path: &Path, table: &str) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

/// Damage the first page of a table's or an index's leaves.
pub fn lose(folder: &Folder, owner: &str) {
    let mut damager = Damager::new(&folder.store(), 1).unwrap();
    let page = damager.any_page_of(owner, PageUse::Leaf).unwrap();
    damager.zeros(page).unwrap();
}

/// Rewrite bytes in the file, as a disk that returns wrong data does.
fn rewrite(folder: &Folder, from: &[u8], to: &[u8]) -> usize {
    assert_eq!(from.len(), to.len());
    let mut bytes = std::fs::read(folder.store()).unwrap();
    let places: Vec<_> = bytes
        .windows(from.len())
        .enumerate()
        .filter(|(_, window)| *window == from)
        .map(|(at, _)| at)
        .collect();
    for at in &places {
        bytes[*at..at + to.len()].copy_from_slice(to);
    }
    std::fs::write(folder.store(), bytes).unwrap();
    places.len()
}

const MANY: &str = "
CREATE TABLE things (id INTEGER PRIMARY KEY, code TEXT NOT NULL, note TEXT);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
INSERT INTO things SELECT i, printf('code-%05d', i), 'a note of some length' FROM n;";

use TableKind::{Judged, Promise, Rebuilt};

#[test]
fn a_table_without_a_rule_ends_the_repair() {
    struct Without;
    impl RepairRules for Without {
        fn tables(&self) -> &[TableRule] {
            &RULES[1..]
        }
        fn settle(&self, _: &Transaction<'_>, _: &[Missing]) -> Result<Settled, RepairRefusal> {
            unreachable!()
        }
    }
    let folder = fresh();
    lose(&folder, "tasks");
    assert_eq!(
        refused(run(&folder, &Without)),
        (refusal::UNKNOWN_TABLE.into(), Some("chats".into()))
    );
}

#[test]
fn a_promise_without_its_table_ends_the_repair() {
    let folder = made(MANY);
    lose(&folder, "things");
    let rules = Few::new(&[("things", Rebuilt), ("gone", Promise)]);
    assert_eq!(
        refused(run(&folder, &rules)),
        (refusal::MISSING_TABLE.into(), Some("gone".into()))
    );
    // A table that isn't a promise may have been dropped by a later version.
    let rules = Few::new(&[("things", Rebuilt), ("gone", Judged)]);
    assert_eq!(repaired(run(&folder, &rules)).emptied, ["things"]);
}

/// Three versions of a program: the second makes a table, the third drops another.
const VERSIONS: &[Migration] = &[
    Migration {
        version: 1,
        statements: MANY,
    },
    Migration {
        version: 2,
        statements: "CREATE TABLE later (id INTEGER PRIMARY KEY, x TEXT UNIQUE);
                     CREATE TABLE early (id INTEGER PRIMARY KEY);",
    },
    Migration {
        version: 3,
        statements: "DROP TABLE early; INSERT INTO later (x) VALUES ('of step 3');",
    },
];

/// The rules of the third version.
struct Stepped {
    steps: Vec<Steps<'static>>,
}

impl Stepped {
    fn new() -> Self {
        let steps = Steps {
            namespace: "few",
            migrations: VERSIONS,
        };
        Self { steps: vec![steps] }
    }
}

impl RepairRules for Stepped {
    fn tables(&self) -> &[TableRule] {
        const TABLES: &[TableRule] = &[
            TableRule {
                name: "things",
                kind: Rebuilt,
            },
            TableRule {
                name: "later",
                kind: Promise,
            },
            TableRule {
                name: "early",
                kind: Promise,
            },
        ];
        TABLES
    }

    fn steps(&self) -> &[Steps<'_>] {
        &self.steps
    }

    fn settle(&self, _: &Transaction<'_>, _: &[Missing]) -> Result<Settled, RepairRefusal> {
        unreachable!("nothing is judged")
    }
}

/// A database that a program has brought up to this version.
fn at_version(version: usize) -> Folder {
    let folder = Folder::new();
    let store = open_sqlite(&descriptor(&folder.store())).unwrap();
    store.migrate("few", &VERSIONS[..version]).unwrap();
    drop(store);
    folder
}

/// Somebody meets damage, updates, and the new version repairs the database
/// before its own steps have run.
#[test]
fn a_database_from_before_the_last_steps_is_repaired_and_then_brought_up_to_date() {
    for version in 1..=3 {
        let folder = at_version(version);
        lose(&folder, "things");
        assert_eq!(repaired(run(&folder, &Stepped::new())).emptied, ["things"]);

        let store = open_sqlite(&descriptor(&folder.store())).unwrap();
        let outcome = store.migrate("few", VERSIONS).unwrap();
        assert_eq!(outcome.applied, 3 - version as u32, "it kept its version");
        drop(store);
        assert_eq!(count(&folder.store(), "later"), 1);
    }
}

#[test]
fn a_table_that_the_recorded_version_has_is_missed() {
    let drop_table = |folder: &Folder, name: &str| {
        let conn = Connection::open(folder.store()).unwrap();
        conn.execute_batch(&format!("DROP TABLE {name}")).unwrap();
        drop(conn);
        lose(folder, "things");
    };
    for (version, table) in [(2, "later"), (2, "early"), (3, "later")] {
        let folder = at_version(version);
        drop_table(&folder, table);
        assert_eq!(
            refused(run(&folder, &Stepped::new())),
            (refusal::MISSING_TABLE.into(), Some(table.into())),
            "version {version}"
        );
    }

    // Without a recorded version, nothing says that the table isn't there yet.
    let folder = at_version(1);
    drop_table(&folder, "cortexkit_schema_version");
    assert_eq!(
        refused(run(&folder, &Stepped::new())),
        (refusal::MISSING_TABLE.into(), Some("later".into()))
    );
    // Steps for another namespace don't say it either.
    let folder = at_version(1);
    lose(&folder, "things");
    let mut other = Stepped::new();
    other.steps[0].namespace = "other";
    assert_eq!(refused(run(&folder, &other)).0, refusal::MISSING_TABLE);
}

/// The version excuses a missing table only if nothing is wrong with it.
#[test]
fn a_damaged_record_of_the_version_ends_the_repair() {
    for owner in [
        "cortexkit_schema_version",
        "sqlite_autoindex_cortexkit_schema_version_1",
    ] {
        let folder = at_version(1);
        lose(&folder, "things");
        lose(&folder, owner);
        let end = run(&folder, &Stepped::new());
        if owner == "cortexkit_schema_version" {
            refused(end);
        } else {
            // Only the index is gone. The table itself is whole.
            repaired(end);
        }
    }
}

#[test]
fn the_helper_checks_the_databases_of_older_versions() {
    let gaps = check_rules_since(&Stepped::new(), "few", 2).unwrap();
    let versions: Vec<_> = gaps.iter().map(|(version, _)| *version).collect();
    assert_eq!(versions, [2, 3]);
    assert!(gaps
        .iter()
        .all(|(_, gaps)| gaps.is_empty() && !gaps.no_steps));
    assert!(check_rules_since(&Stepped::new(), "other", 1).is_err());

    // A rule for a table that a step has removed is right, and has to stay.
    let folder = at_version(3);
    let conn = Connection::open(folder.store()).unwrap();
    let gaps = check_rules(&conn, &Stepped::new()).unwrap();
    assert!(gaps.is_empty(), "{gaps:?}");
    conn.execute_batch("DROP TABLE later").unwrap();
    let gaps = check_rules(&conn, &Stepped::new()).unwrap();
    assert_eq!(gaps.rules_without_table, ["later"]);

    // An older version can have a table that nobody thought of any more.
    struct Forgets(Stepped);
    impl RepairRules for Forgets {
        fn tables(&self) -> &[TableRule] {
            &self.0.tables()[..2]
        }
        fn steps(&self) -> &[Steps<'_>] {
            self.0.steps()
        }
        fn settle(&self, _: &Transaction<'_>, _: &[Missing]) -> Result<Settled, RepairRefusal> {
            unreachable!()
        }
    }
    let gaps = check_rules_since(&Forgets(Stepped::new()), "few", 1).unwrap();
    let without: Vec<_> = gaps
        .iter()
        .map(|(_, gaps)| gaps.tables_without_rule.join(" "))
        .collect();
    assert_eq!(without, ["", "early", ""]);
}

#[test]
fn the_helper_names_what_doesnt_fit() {
    let folder = fresh();
    let conn = Connection::open(folder.store()).unwrap();
    let gaps = check_rules(&conn, &Rules).unwrap();
    assert!(gaps.is_empty(), "{gaps:?}");
    assert_eq!(gaps.promises_without_full_index, ["sent", "identity"]);

    conn.execute_batch("CREATE TABLE added (x); DROP TABLE identity;")
        .unwrap();
    let gaps = check_rules(&conn, &Rules).unwrap();
    assert_eq!(gaps.tables_without_rule, ["added"]);
    assert_eq!(gaps.rules_without_table, ["identity"]);
    assert!(!gaps.is_empty());
}

#[test]
fn a_store_that_is_open_isnt_repaired() {
    let folder = made(MANY);
    lose(&folder, "things");
    let store = open_sqlite(&descriptor(&folder.store())).unwrap();
    let rules = Few::new(&[("things", Rebuilt)]);
    assert_eq!(refused(run(&folder, &rules)).0, refusal::FILES_IN_USE);
    drop(store);
    repaired(run(&folder, &rules));
}

#[test]
fn a_database_of_another_module_isnt_repaired() {
    let folder = made(MANY);
    lose(&folder, "things");
    let mut other = descriptor(&folder.store());
    other.module_id = "another".into();
    let end = repair_sqlite(&other, &Few::new(&[("things", Rebuilt)]), &mut |_| {}).unwrap();
    assert_eq!(refused(end).0, refusal::FOREIGN_DATABASE);
}

#[test]
fn a_newer_database_is_refused_before_its_rows_are_read() {
    struct Older;
    impl RepairRules for Older {
        fn tables(&self) -> &[TableRule] {
            const TABLES: &[TableRule] = &[TableRule {
                name: "things",
                kind: Rebuilt,
            }];
            TABLES
        }
        fn accept(&self, new: &Connection) -> Result<(), RepairRefusal> {
            let version: i64 = new
                .query_row(
                    "SELECT max(version) FROM cortexkit_schema_version WHERE namespace = 'few'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let rows: i64 = new
                .query_row("SELECT count(*) FROM things", [], |row| row.get(0))
                .unwrap();
            assert_eq!((version, rows), (1, 0));
            Err(RepairRefusal::new("database_newer", None, "version 1"))
        }
        fn settle(&self, _: &Transaction<'_>, _: &[Missing]) -> Result<Settled, RepairRefusal> {
            unreachable!()
        }
    }
    let folder = made(MANY);
    lose(&folder, "things");
    let before = std::fs::read(folder.store()).unwrap();
    assert_eq!(refused(run(&folder, &Older)).0, "database_newer");
    assert!(std::fs::read(folder.store()).unwrap() == before);
}

#[test]
fn a_disk_without_space_is_told_before_anything_is_written() {
    let folder = made(MANY);
    lose(&folder, "things");
    let directory = folder.store().parent().unwrap().to_path_buf();
    let size = std::fs::metadata(folder.store()).unwrap().len();
    limit_free_space(&directory, size);
    match run(&folder, &Few::new(&[("things", Rebuilt)])) {
        RepairEnd::NoSpace {
            needed_bytes,
            free_bytes,
        } => {
            assert_eq!(free_bytes, size);
            assert!(needed_bytes > size, "{needed_bytes}");
        }
        other => panic!("{other:?}"),
    }
    assert!(!directory.join("damaged-store").exists());
}

#[test]
fn a_refusal_of_the_program_changes_nothing() {
    let folder = made(MANY);
    lose(&folder, "things");
    let before = std::fs::read(folder.store()).unwrap();
    let mut rules = Few::new(&[("things", Judged)]);
    rules.settle = |tx, missing| {
        tx.execute("DELETE FROM things", []).unwrap();
        // Without an index, only the range is known.
        assert_eq!((missing.len(), missing[0].exact), (1, false));
        assert!(!missing[0].ranges.is_empty() && missing[0].rows.is_empty());
        Err(RepairRefusal::new("not_today", Some("things"), "no"))
    };
    assert_eq!(
        refused(run(&folder, &rules)),
        ("not_today".into(), Some("things".into()))
    );
    assert!(std::fs::read(folder.store()).unwrap() == before);
    assert_eq!(
        kept_damaged_copies(&descriptor(&folder.store())).unwrap(),
        []
    );
}

#[test]
fn the_program_decides_only_when_something_judged_is_missing() {
    let folder = made(
        "CREATE TABLE a (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO a VALUES (1, 'x');
         CREATE TABLE b (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO b VALUES (1, 'x');",
    );
    lose(&folder, "a");
    let mut rules = Few::new(&[("a", Rebuilt), ("b", Judged)]);
    rules.settle = |_, _| panic!("nothing of b is missing");
    let report = repaired(run(&folder, &rules));
    assert_eq!(
        (report.settled, report.emptied),
        (None, vec!["a".to_owned()])
    );

    lose(&folder, "b");
    rules.settle = |_, missing| {
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].table, "b");
        Ok(Settled::new(vec!["thing 1".into()], Vec::new()))
    };
    let report = repaired(run(&folder, &rules));
    assert_eq!(report.settled.unwrap().removed, ["thing 1"]);
}

#[test]
fn a_foreign_key_that_leads_nowhere_ends_the_repair() {
    let folder = made(
        "CREATE TABLE parents (id INTEGER PRIMARY KEY, x TEXT);
         CREATE TABLE children (id INTEGER PRIMARY KEY, parent REFERENCES parents(id) ON DELETE CASCADE);
         INSERT INTO parents VALUES (1, 'x'); INSERT INTO children VALUES (1, 1);",
    );
    lose(&folder, "parents");
    // Emptying the parents must not take the children with it unseen.
    let rules = Few::new(&[("parents", Rebuilt), ("children", Judged)]);
    assert_eq!(
        refused(run(&folder, &rules)),
        (refusal::FOREIGN_KEY_BROKEN.into(), Some("children".into()))
    );
}

#[test]
fn a_lost_counter_goes_far_beyond_every_known_number() {
    let folder = made(
        "CREATE TABLE counted (id INTEGER PRIMARY KEY AUTOINCREMENT, x TEXT);
         INSERT INTO counted VALUES (70, 'x'), (900, 'x'); DELETE FROM counted WHERE id = 900;
         CREATE TABLE unused (id INTEGER PRIMARY KEY AUTOINCREMENT);",
    );
    let rules = Few::new(&[("counted", Judged), ("unused", Judged)]);
    let next = |folder: &Folder, table: &str| -> i64 {
        let conn = Connection::open(folder.store()).unwrap();
        conn.execute(&format!("INSERT INTO {table} DEFAULT VALUES"), [])
            .unwrap();
        conn.last_insert_rowid()
    };

    // With its counter, the table never gives a number twice.
    lose(&folder, "cortexkit_schema_version");
    assert_eq!(refused(run(&folder, &rules)).0, refusal::PROMISE_MISSING);

    let folder = made(
        "CREATE TABLE counted (id INTEGER PRIMARY KEY AUTOINCREMENT, x TEXT);
         INSERT INTO counted VALUES (70, 'x'), (900, 'x'); DELETE FROM counted WHERE id = 900;
         CREATE TABLE other (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO other VALUES (1, 'x');",
    );
    lose(&folder, "other");
    let rules = Few::new(&[("counted", Judged), ("other", Rebuilt)]);
    assert_eq!(repaired(run(&folder, &rules)).renumbered, [""; 0]);
    assert_eq!(next(&folder, "counted"), 901);

    lose(&folder, "sqlite_sequence");
    let report = repaired(run(&folder, &rules));
    assert_eq!(report.renumbered, ["counted"]);
    assert_eq!(report.missing, []);
    assert_eq!(next(&folder, "counted"), 901 + 1_000_000 + 1);
}

#[test]
fn a_counter_that_is_only_partly_there_is_lost_too() {
    let break_it = |statement: &str| {
        let folder = made(
            "CREATE TABLE counted (id INTEGER PRIMARY KEY AUTOINCREMENT, x TEXT);
             INSERT INTO counted VALUES (70, 'x');
             CREATE TABLE unused (id INTEGER PRIMARY KEY AUTOINCREMENT);
             CREATE TABLE other (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO other VALUES (1, 'x');",
        );
        let conn = Connection::open(folder.store()).unwrap();
        conn.execute_batch(&format!("PRAGMA writable_schema = ON; {statement}"))
            .unwrap();
        drop(conn);
        lose(&folder, "other");
        folder
    };
    for statement in [
        "DELETE FROM sqlite_sequence WHERE name = 'counted'",
        "UPDATE sqlite_sequence SET seq = 'x' WHERE name = 'counted'",
        "UPDATE sqlite_sequence SET seq = 5 WHERE name = 'counted'",
        "DELETE FROM sqlite_schema WHERE name = 'sqlite_sequence'",
    ] {
        let rules = Few::new(&[("counted", Judged), ("unused", Judged), ("other", Rebuilt)]);
        let folder = break_it(statement);
        let report = repaired(run(&folder, &rules));
        assert!(report.renumbered.contains(&"counted".into()), "{statement}");
        let conn = Connection::open(folder.store()).unwrap();
        conn.execute("INSERT INTO counted (x) VALUES ('y')", [])
            .unwrap();
        assert_eq!(conn.last_insert_rowid(), 70 + 1_000_000 + 1, "{statement}");

        let rules = Few::new(&[("counted", Promise), ("unused", Judged), ("other", Rebuilt)]);
        let end = run(&break_it(statement), &rules);
        assert_eq!(
            refused(end),
            (refusal::PROMISE_IN_DOUBT.into(), Some("counted".into())),
            "{statement}"
        );
    }
}

#[test]
fn rows_that_a_scan_doesnt_miss_are_missed_by_an_index() {
    // A write that never reached the disk: the page is an old version of
    // itself, whole in every way.
    let folder = made(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, owner INTEGER);
         CREATE INDEX by_owner ON things (owner);
         INSERT INTO things VALUES (1, 10), (2, 20);",
    );
    let page = Damager::new(&folder.store(), 1)
        .unwrap()
        .any_page_of("things", PageUse::Leaf)
        .unwrap();
    let old = Damager::new(&folder.store(), 1)
        .unwrap()
        .read(page)
        .unwrap();
    Connection::open(folder.store())
        .unwrap()
        .execute_batch("INSERT INTO things VALUES (3, 30), (4, 40);")
        .unwrap();
    Damager::new(&folder.store(), 1)
        .unwrap()
        .write(page, &old)
        .unwrap();

    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let missing = &report.missing[0];
    assert!(missing.exact);
    let rows: Vec<_> = missing
        .rows
        .iter()
        .map(|row| row.row_number.unwrap())
        .collect();
    assert_eq!(rows, [3, 4]);
    assert_eq!(missing.rows[1].column("OWNER"), Some(&40.into()));
}

/// A table that has grown, with the inner page from before.
fn with_an_old_inner_page(statements: &'static str) -> Folder {
    let folder = made(statements);
    let inner = |folder: &Folder| {
        let mut damager = Damager::new(&folder.store(), 1).unwrap();
        damager.any_page_of("things", PageUse::Inner).unwrap()
    };
    let page = inner(&folder);
    let old = Damager::new(&folder.store(), 1)
        .unwrap()
        .read(page)
        .unwrap();
    Connection::open(folder.store())
        .unwrap()
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 2001 UNION ALL SELECT i + 1 FROM n WHERE i < 2300)
             INSERT INTO things SELECT i, printf('code-%05d', i), 'a note of some length' FROM n;",
        )
        .unwrap();
    assert_eq!(
        inner(&folder),
        page,
        "the test needs a tree that hasn't become higher"
    );
    Damager::new(&folder.store(), 1)
        .unwrap()
        .write(page, &old)
        .unwrap();
    folder
}

#[test]
fn a_page_that_nothing_refers_to_puts_a_promise_in_doubt() {
    let folder = with_an_old_inner_page(MANY);
    let rules = Few::new(&[("things", Promise)]);
    assert_eq!(
        refused(run(&folder, &rules)),
        (refusal::PROMISE_IN_DOUBT.into(), Some("things".into()))
    );
}

#[test]
fn a_full_index_turns_doubt_into_proof() {
    const INDEXED: &str = "
CREATE TABLE things (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE, note TEXT);
CREATE TABLE others (id INTEGER PRIMARY KEY, code TEXT, note TEXT);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
INSERT INTO things SELECT i, printf('code-%05d', i), 'a note of some length' FROM n;
INSERT INTO others SELECT id + 10000, code, note FROM things;";
    const NOT_INDEXED: &str = "
CREATE TABLE things (id INTEGER PRIMARY KEY, code TEXT NOT NULL, note TEXT);
CREATE TABLE others (id INTEGER PRIMARY KEY, code TEXT, note TEXT);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
INSERT INTO things SELECT i, printf('code-%05d', i), 'a note of some length' FROM n;
INSERT INTO others SELECT id + 10000, code, note FROM things;";
    let rules = Few::new(&[("things", Promise), ("others", Rebuilt)]);
    // The index knows the rows that the old page doesn't lead to.
    assert_eq!(
        refused(run(&with_an_old_inner_page(INDEXED), &rules)),
        (refusal::PROMISE_MISSING.into(), Some("things".into()))
    );
    // Without its inner page, the leaves of the other table could be this one's.
    for (statements, whole) in [(INDEXED, true), (NOT_INDEXED, false)] {
        let folder = made(statements);
        let mut damager = Damager::new(&folder.store(), 1).unwrap();
        let page = damager.any_page_of("others", PageUse::Inner).unwrap();
        damager.zeros(page).unwrap();
        let end = run(&folder, &rules);
        if whole {
            assert_eq!(repaired(end).emptied, ["others"]);
        } else {
            assert_eq!(refused(end).0, refusal::PROMISE_IN_DOUBT);
        }
    }
}

#[test]
fn pages_that_cant_be_a_promises_dont_put_it_in_doubt() {
    // The rows that lost their inner page have numbers among those of the
    // promise, or more columns than it has. In the first case, they could be a
    // newer version of its rows, so only an index settles it.
    for (other, index, is_whole) in [
        ("id INTEGER PRIMARY KEY, code TEXT", "", false),
        (
            "id INTEGER PRIMARY KEY, code TEXT",
            "CREATE INDEX by_code ON things (code);",
            true,
        ),
        ("a, b, c, d", "", true),
    ] {
        let statements: &'static str = Box::leak(
            format!(
                "{MANY} {index} CREATE TABLE others ({other});
                 INSERT INTO others SELECT {} FROM things;",
                if other.starts_with("id") {
                    "id, code"
                } else {
                    "9000 + id, code, note, 1"
                }
            )
            .into_boxed_str(),
        );
        let folder = made(statements);
        let mut damager = Damager::new(&folder.store(), 1).unwrap();
        let page = damager.any_page_of("others", PageUse::Inner).unwrap();
        damager.zeros(page).unwrap();
        let rules = Few::new(&[("things", Promise), ("others", Rebuilt)]);
        let end = run(&folder, &rules);
        if !is_whole {
            assert_eq!(refused(end).0, refusal::PROMISE_IN_DOUBT);
            continue;
        }
        assert_eq!(repaired(end).emptied, ["others"]);
        assert_eq!(count(&folder.store(), "things"), 2000);
    }
}

#[test]
fn of_two_rows_with_one_unique_value_neither_is_kept() {
    // The value is in the table once and in the index once; change the longer
    // of the two, which is the table's.
    let folder = made(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, note TEXT, code TEXT);
         CREATE UNIQUE INDEX by_code ON things (code);
         CREATE TABLE plain (id INTEGER PRIMARY KEY, note TEXT, code TEXT UNIQUE);
         INSERT INTO things VALUES (1, 'note', 'code-1'), (2, 'note', 'code-2'), (3, 'note', 'code-3');
         INSERT INTO plain VALUES (1, 'mark', 'made-1'), (2, 'mark', 'made-2'), (3, 'mark', 'made-3');",
    );
    assert_eq!(rewrite(&folder, b"notecode-2", b"notecode-3"), 1);
    assert_eq!(rewrite(&folder, b"markmade-2", b"markmade-3"), 1);
    let rules = Few::new(&[("things", Judged), ("plain", Judged)]);
    let report = repaired(run(&folder, &rules));
    assert_eq!(report.missing.len(), 2);
    for missing in &report.missing {
        // The row that has the value rightly can't be told from the other one
        // by the unique index, so both are named, with what they held.
        assert_eq!(numbers(missing), [2, 3], "{missing:?}");
        assert!(missing.rows.iter().all(|row| row.column("note").is_some()));
    }
    assert_eq!(count(&folder.store(), "things"), 1);
    assert_eq!(count(&folder.store(), "plain"), 1);
}

pub fn numbers(missing: &Missing) -> Vec<i64> {
    let rows = missing.rows.iter();
    rows.map(|row| row.row_number.unwrap()).collect()
}

pub fn disputed(missing: &Missing) -> Vec<i64> {
    let rows = missing.disputed.iter();
    rows.map(|row| row.row_number.unwrap()).collect()
}

/// The same when the table says what SQLite does with such a row, and for a key
/// that isn't the row number. The index that would tell is damaged, too.
#[test]
fn a_conflict_clause_doesnt_drop_a_row_unseen() {
    for column in [
        "code TEXT UNIQUE",
        "code TEXT UNIQUE ON CONFLICT IGNORE",
        "code TEXT UNIQUE ON CONFLICT REPLACE",
        "code TEXT PRIMARY KEY",
        "code TEXT PRIMARY KEY ON CONFLICT REPLACE",
        "code TEXT COLLATE NOCASE UNIQUE",
    ] {
        let folder = made(leak(format!(
            "CREATE TABLE things (note TEXT, {column});
             INSERT INTO things VALUES ('note', 'code-1'), ('note', 'code-2'), ('note', 'code-3');"
        )));
        assert_eq!(rewrite(&folder, b"notecode-2", b"notecode-3"), 1);
        lose(&folder, "sqlite_autoindex_things_1");
        let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
        assert_eq!(numbers(&report.missing[0]), [2, 3], "{column}");
        assert_eq!(count(&folder.store(), "things"), 1, "{column}");
        let rules = Few::new(&[("things", Promise)]);
        let folder = made(leak(format!(
            "CREATE TABLE things (note TEXT, {column});
             INSERT INTO things VALUES ('note', 'code-2'), ('note', 'code-3');"
        )));
        assert_eq!(rewrite(&folder, b"notecode-2", b"notecode-3"), 1);
        lose(&folder, "sqlite_autoindex_things_1");
        assert_eq!(refused(run(&folder, &rules)).0, refusal::PROMISE_MISSING);
    }
}

pub fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

#[test]
fn a_row_that_contradicts_an_index_stays_and_is_named() {
    const TWO_INDEXES: &str = "
CREATE TABLE things (id INTEGER PRIMARY KEY, note TEXT, code TEXT, owner INTEGER);
CREATE INDEX by_code ON things (code);
CREATE INDEX by_owner ON things (owner);
INSERT INTO things VALUES (1, 'note', 'code-1', 7), (2, 'note', 'code-2', 8), (3, 'note', 'code-3', 9);";
    let folder = made(TWO_INDEXES);
    assert_eq!(rewrite(&folder, b"notecode-2", b"notecode-X"), 1);
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let missing = &report.missing[0];
    assert!(!missing.exact && missing.rows.is_empty(), "{missing:?}");
    let [row] = missing.disputed.as_slice() else {
        panic!("{missing:?}");
    };
    let code = |columns: &[(String, Value)]| {
        let mut columns = columns.iter();
        columns.find(|(name, _)| name == "code").unwrap().1.clone()
    };
    assert_eq!(row.row_number, Some(2));
    assert_eq!(code(&row.table), Value::Text("code-X".into()));
    assert_eq!(
        code(row.index.as_ref().unwrap()),
        Value::Text("code-2".into())
    );
    assert_eq!(count(&folder.store(), "things"), 3);
    assert_eq!(report.settled, Some(Settled::default()));

    let folder = made(TWO_INDEXES);
    assert_eq!(rewrite(&folder, b"notecode-2", b"notecode-X"), 1);
    let end = run(&folder, &Few::new(&[("things", Promise)]));
    assert_eq!(refused(end).0, refusal::PROMISE_IN_DOUBT);
}

/// Put back what some pages held before a statement ran, as when these writes
/// never reached the disk.
pub fn undo_pages(folder: &Folder, pages: &[u32], statement: &str) {
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let old: Vec<_> = pages
        .iter()
        .map(|page| damager.read(*page).unwrap())
        .collect();
    Connection::open(folder.store())
        .unwrap()
        .execute_batch(statement)
        .unwrap();
    let damager = Damager::new(&folder.store(), 1).unwrap();
    for (page, old) in pages.iter().zip(old) {
        damager.write(*page, &old).unwrap();
    }
}

pub fn root(folder: &Folder, name: &str) -> u32 {
    Connection::open(folder.store())
        .unwrap()
        .query_row(
            "SELECT rootpage FROM sqlite_schema WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn an_index_that_is_out_of_date_removes_no_row_and_proves_nothing() {
    const STATEMENTS: &str = "
CREATE TABLE things (id INTEGER PRIMARY KEY, owner INTEGER, code TEXT);
CREATE INDEX by_owner ON things (owner);
CREATE INDEX by_code ON things (code);
INSERT INTO things VALUES (1, 10, 'one'), (2, 20, 'two'), (3, 30, 'three');";
    const LATER: &str = "INSERT INTO things VALUES (4, 40, 'four'), (5, 50, 'five');
                         DELETE FROM things WHERE id = 2;";
    let rules = Few::new(&[("things", Judged)]);
    let folder = made(STATEMENTS);
    let index = root(&folder, "by_owner");
    undo_pages(&folder, &[index], LATER);
    let report = repaired(run(&folder, &rules));
    let missing = &report.missing[0];
    // The row that was deleted is still in the old index. It can as well have
    // been lost.
    assert_eq!(numbers(missing), [2]);
    assert_eq!(disputed(missing), [4, 5]);
    assert!(!missing.exact);
    assert_eq!(count(&folder.store(), "things"), 4);

    // With the table's page lost as well, nothing names every missing row.
    let folder = made(STATEMENTS);
    undo_pages(&folder, &[index], LATER);
    lose(&folder, "things");
    let report = repaired(run(&folder, &rules));
    let missing = &report.missing[0];
    assert!(!missing.exact, "{missing:?}");
    assert_eq!(numbers(missing), [1, 2, 3, 4, 5]);
    assert!(missing.ranges.iter().any(|range| range.contains(6)));

    let folder = made(STATEMENTS);
    undo_pages(&folder, &[index], LATER);
    let end = run(&folder, &Few::new(&[("things", Promise)]));
    assert!(matches!(end, RepairEnd::NotRepairable(_)), "{end:?}");
}

#[test]
fn a_table_that_has_grown_from_one_page_is_missed_by_its_leaves() {
    // The table was one page. The write of its new root never reached the disk,
    // so the old page is still a whole table.
    let grow = "WITH RECURSIVE n(i) AS (SELECT 11 UNION ALL SELECT i + 1 FROM n WHERE i < 900)
                INSERT INTO things SELECT i, 'a note of some length' FROM n;";
    let make = || {
        let folder = made(
            "CREATE TABLE things (id INTEGER PRIMARY KEY, note TEXT);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10)
             INSERT INTO things SELECT i, 'a note of some length' FROM n;",
        );
        let page = root(&folder, "things");
        undo_pages(&folder, &[page], grow);
        assert_eq!(count(&folder.store(), "things"), 10);
        folder
    };
    let end = run(&make(), &Few::new(&[("things", Promise)]));
    assert_eq!(refused(end).0, refusal::PROMISE_IN_DOUBT);
    let report = repaired(run(&make(), &Few::new(&[("things", Rebuilt)])));
    assert_eq!(report.emptied, ["things"]);
    let report = repaired(run(&make(), &Few::new(&[("things", Judged)])));
    assert!(!report.missing[0].exact);
    assert!(report.missing[0]
        .ranges
        .iter()
        .any(|range| range.contains(900)));
}

#[test]
fn a_table_and_its_index_that_are_out_of_date_together_are_in_doubt() {
    let folder = made(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
         INSERT INTO things SELECT i, printf('code-%05d', i) FROM n;",
    );
    let damager = Damager::new(&folder.store(), 1).unwrap();
    // Every page that the later commit changes in place, except for the new ones.
    let pages: Vec<u32> = damager
        .pages
        .iter()
        .filter(|page| page.owner == "things" || page.owner == "sqlite_autoindex_things_1")
        .map(|page| page.page)
        .collect();
    undo_pages(
        &folder,
        &pages,
        "WITH RECURSIVE n(i) AS (SELECT 2001 UNION ALL SELECT i + 1 FROM n WHERE i < 2600)
         INSERT INTO things SELECT i, printf('code-%05d', i) FROM n;",
    );
    assert_eq!(count(&folder.store(), "things"), 2000);
    let end = run(&folder, &Few::new(&[("things", Promise)]));
    assert_eq!(
        refused(end),
        (refusal::PROMISE_IN_DOUBT.into(), Some("things".into()))
    );
}

#[test]
fn a_table_for_one_row_isnt_put_in_doubt_by_another_tables_pages() {
    let folder = made(
        "CREATE TABLE one (id INTEGER PRIMARY KEY CHECK (id = 1), note TEXT);
         INSERT INTO one VALUES (1, 'the only one');
         CREATE TABLE many (id INTEGER PRIMARY KEY, note TEXT);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
         INSERT INTO many SELECT i + 10, 'a note of some length' FROM n;",
    );
    let mut damager = Damager::new(&folder.store(), 1).unwrap();
    let page = damager.any_page_of("many", PageUse::Inner).unwrap();
    damager.zeros(page).unwrap();
    let rules = Few::new(&[("one", Promise), ("many", Rebuilt)]);
    assert_eq!(repaired(run(&folder, &rules)).emptied, ["many"]);
}

#[test]
fn an_index_entry_whose_row_number_isnt_a_number_proves_nothing() {
    let folder = made(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE);
         INSERT INTO things VALUES (42, 'the code');",
    );
    lose(&folder, "things");
    // Header of three bytes, a text of 8 bytes, a number of one byte. A blob of
    // one byte has the same length.
    let entry = [&[3, 29, 1][..], b"the code", &[42]].concat();
    let blob = [&[3, 29, 14][..], b"the code", &[42]].concat();
    assert_eq!(rewrite(&folder, &entry, &blob), 1);
    let end = run(&folder, &Few::new(&[("things", Promise)]));
    assert_eq!(refused(end).0, refusal::PROMISE_MISSING);
}

#[test]
fn a_long_value_that_ends_in_zeros_stays() {
    // One page behind the row's own holds nothing but zeros.
    let folder = made(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, owner INTEGER, content BLOB);
         CREATE INDEX by_owner ON things (owner);
         INSERT INTO things VALUES (1, 5, NULL);
         CREATE TABLE other (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO other VALUES (1, 'x');",
    );
    let make = |length: i64| {
        let conn = Connection::open(folder.store()).unwrap();
        let mut content = vec![7u8; length as usize - 4092];
        content.extend([0; 4092]);
        conn.execute("UPDATE things SET content = ?1", [content])
            .unwrap();
    };
    // Whatever stays on the row's own page, one of these lengths leaves exactly
    // the zeros for the last one.
    let mut tried = 0;
    for length in 8000..8000 + 4092 {
        make(length);
        let damager = Damager::new(&folder.store(), 1).unwrap();
        let last = damager
            .pages_of("things", PageUse::Overflow)
            .into_iter()
            .find(|page| damager.is_last_part(*page).unwrap())
            .unwrap();
        if damager.read(last).unwrap().iter().any(|byte| *byte != 0) {
            continue;
        }
        tried += 1;
        let rules = Few::new(&[("things", Judged), ("other", Rebuilt)]);
        assert_eq!(run(&folder, &rules), RepairEnd::NotDamaged);
        lose(&folder, "by_owner");
        assert_eq!(repaired(run(&folder, &rules)).missing, []);
        assert_eq!(count(&folder.store(), "things"), 1);
        break;
    }
    assert_eq!(tried, 1);
}

#[test]
fn settling_may_not_take_a_promise_along() {
    const PARENTS: &str = "
CREATE TABLE parents (id INTEGER PRIMARY KEY, x TEXT);
CREATE TABLE marks (parent INTEGER PRIMARY KEY, n INTEGER);
INSERT INTO parents VALUES (1, 'x'), (2, 'y');
CREATE TABLE lost (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO lost VALUES (1, 'x');
CREATE TABLE counts (id INTEGER PRIMARY KEY, n INTEGER); INSERT INTO counts VALUES (1, 1);";
    let rules = || {
        let mut rules = Few::new(&[
            ("parents", Judged),
            ("marks", Judged),
            ("children", Promise),
            ("lost", Judged),
            ("counts", Rebuilt),
        ]);
        rules.settle = |tx, _| {
            tx.execute("DELETE FROM parents WHERE id = 1", []).unwrap();
            Ok(Settled::new(vec!["1".into()], Vec::new()))
        };
        rules
    };
    for (what, more) in [
        (
            "a foreign key",
            "CREATE TABLE children (id INTEGER PRIMARY KEY, parent REFERENCES parents(id) ON DELETE CASCADE);
             INSERT INTO children VALUES (1, 1), (2, 2);",
        ),
        (
            "a trigger that changes a value",
            "CREATE TABLE children (parent TEXT PRIMARY KEY, n INTEGER) WITHOUT ROWID;
             INSERT INTO children VALUES ('1', 1), ('2', 2);
             CREATE TRIGGER gone AFTER DELETE ON parents BEGIN
                 UPDATE children SET n = 9 WHERE parent = CAST(old.id AS TEXT);
             END;",
        ),
    ] {
        let folder = made(leak(format!("{PARENTS} {more}")));
        lose(&folder, "lost");
        let before = std::fs::read(folder.store()).unwrap();
        assert_eq!(
            refused(run(&folder, &rules())),
            (refusal::PROMISE_CHANGED.into(), Some("children".into())),
            "{what}"
        );
        assert!(std::fs::read(folder.store()).unwrap() == before, "{what}");
    }

    // What a trigger puts into an emptied table would be taken for all of it.
    let folder = made(leak(format!(
        "{PARENTS} CREATE TABLE children (id INTEGER PRIMARY KEY);
         CREATE TRIGGER gone AFTER DELETE ON parents BEGIN
             INSERT INTO counts VALUES (7, 1);
         END;"
    )));
    lose(&folder, "lost");
    lose(&folder, "counts");
    assert_eq!(repaired(run(&folder, &rules())).emptied, ["counts"]);
    assert_eq!(count(&folder.store(), "counts"), 0);
    assert_eq!(count(&folder.store(), "parents"), 1);
}

#[test]
fn a_key_that_is_ordered_in_its_own_way_finds_its_row() {
    // The column doesn't tell 'A' from 'a', but the key does.
    let folder = made(
        "CREATE TABLE things (k TEXT COLLATE NOCASE, n INTEGER, note TEXT,
             PRIMARY KEY (k COLLATE BINARY)) WITHOUT ROWID;
         CREATE INDEX by_n ON things (n);
         INSERT INTO things VALUES ('A', 1, 'first'), ('a', 2, 'second'), ('b', 30, 'third');",
    );
    let rules = Few::new(&[("things", Judged)]);
    assert_eq!(run(&folder, &rules), RepairEnd::NotDamaged);
    // The index gets another number for 'a'.
    let before = [&[4, 1, 15][..], &[2], b"a"].concat();
    let after = [&[4, 1, 15][..], &[9], b"a"].concat();
    let changed = rewrite(&folder, &before[1..], &after[1..]);
    assert!(changed > 0, "the test needs the index entry");
    let report = repaired(run(&folder, &rules));
    let [row] = report.missing[0].disputed.as_slice() else {
        panic!("{report:?}");
    };
    assert!(row.table.contains(&("k".into(), Value::Text("a".into()))));
    assert_eq!(count(&folder.store(), "things"), 3);

    // Behind a zero byte, SQLite's NOCASE looks at the length only.
    let folder = made(
        "CREATE TABLE things (k TEXT COLLATE NOCASE, n INTEGER, PRIMARY KEY (k, n)) WITHOUT ROWID;
         INSERT INTO things VALUES ('a' || char(0) || 'z', 1), ('a' || char(0) || 'a', 2);",
    );
    assert_eq!(run(&folder, &rules), RepairEnd::NotDamaged);
}

#[test]
fn a_key_that_is_too_long_to_name_isnt_called_exact() {
    let folder = made(
        "CREATE TABLE things (k TEXT PRIMARY KEY, n INTEGER) WITHOUT ROWID;
         CREATE INDEX by_n ON things (n);
         INSERT INTO things VALUES (printf('%.*c', 70000, 'k'), 1);",
    );
    lose(&folder, "things");
    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let missing = &report.missing[0];
    assert!(
        !missing.exact && !missing.key_ranges.is_empty(),
        "{missing:?}"
    );
}

#[test]
fn an_index_from_before_descending_order_is_compared_as_it_was() {
    let folder = Folder::new();
    std::fs::create_dir_all(folder.store().parent().unwrap()).unwrap();
    let conn = Connection::open(folder.store()).unwrap();
    conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_LEGACY_FILE_FORMAT,
        true,
    )
    .unwrap();
    conn.execute_batch(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, n INTEGER);
         CREATE INDEX by_n ON things (n DESC);
         INSERT INTO things VALUES (1, 10), (2, 20), (3, 30);
         CREATE TABLE other (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO other VALUES (1, 'x');",
    )
    .unwrap();
    drop(conn);
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    lose(&folder, "other");
    let rules = Few::new(&[("things", Judged), ("other", Rebuilt)]);
    let report = repaired(run(&folder, &rules));
    assert_eq!(report.missing.len(), 1);
    assert_eq!(count(&folder.store(), "things"), 3);
}

#[test]
fn a_table_that_only_sounds_like_a_part_of_a_search_table_is_its_own() {
    let folder = made(
        "CREATE VIRTUAL TABLE s USING fts5(body, content='', columnsize=0);
         INSERT INTO s (rowid, body) VALUES (1, 'some words');
         CREATE TABLE s_docsize (id INTEGER PRIMARY KEY, kept TEXT);
         INSERT INTO s_docsize VALUES (1, 'a promise');",
    );
    let conn = Connection::open(folder.store()).unwrap();
    let gaps = check_rules(&conn, &Few::new(&[("s", Rebuilt)])).unwrap();
    assert_eq!(gaps.tables_without_rule, ["s_docsize"]);
    drop(conn);
    lose(&folder, "s_data");
    let rules = Few::new(&[("s", Rebuilt), ("s_docsize", Promise)]);
    assert_eq!(repaired(run(&folder, &rules)).emptied, ["s"]);
    assert_eq!(count(&folder.store(), "s_docsize"), 1);
}

#[test]
fn lost_settings_of_a_search_table_are_named() {
    let folder = made(
        "CREATE VIRTUAL TABLE s USING fts5(body);
         INSERT INTO s (body) VALUES ('some words');
         INSERT INTO s (s, rank) VALUES ('rank', 'bm25(5.0)');",
    );
    lose(&folder, "s_config");
    let report = repaired(run(&folder, &Few::new(&[("s", Judged)])));
    assert_eq!(report.missing.len(), 1);
    assert_eq!(report.missing[0].table, "s_config");
    assert_eq!(count(&folder.store(), "s"), 1);
}

#[test]
fn damaged_tables_of_other_modules_are_emptied_or_refused() {
    let make = || {
        let folder = made(
            "CREATE VIRTUAL TABLE places USING rtree(id, x0, x1);
             INSERT INTO places VALUES (1, 0, 1);
             CREATE VIRTUAL TABLE old USING fts4(body);
             INSERT INTO old (body) VALUES ('some words');",
        );
        lose(&folder, "places_node");
        lose(&folder, "old_content");
        folder
    };
    let folder = make();
    let report = repaired(run(
        &folder,
        &Few::new(&[("places", Rebuilt), ("old", Rebuilt)]),
    ));
    assert_eq!(report.emptied, ["places", "old"]);
    assert_eq!(count(&folder.store(), "places"), 0);
    let end = run(&make(), &Few::new(&[("places", Promise), ("old", Rebuilt)]));
    assert_eq!(refused(end).0, refusal::PROMISE_MISSING);
}

#[test]
fn what_cant_be_understood_is_refused_by_name() {
    // Somebody's own collation, module and tokenizer: SQLite alone can't read
    // them. Their names are changed in the file, where all have equal lengths.
    let cases: [(&'static str, &[u8], &[u8], &str); 3] = [
        (
            "CREATE TABLE damaged (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO damaged VALUES (1, 'x');
             CREATE TABLE odd (id INTEGER PRIMARY KEY, x TEXT COLLATE NOCASE UNIQUE);",
            b"COLLATE NOCASE",
            b"COLLATE NOCASX",
            refusal::UNKNOWN_COLLATION,
        ),
        (
            "CREATE TABLE damaged (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO damaged VALUES (1, 'x');
             CREATE VIRTUAL TABLE odd USING fts5(x);",
            b"USING fts5",
            b"USING mine",
            refusal::UNKNOWN_MODULE,
        ),
        (
            "CREATE TABLE damaged (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO damaged VALUES (1, 'x');
             CREATE TABLE odd (id INTEGER PRIMARY KEY, x TEXT);",
            b"CREATE TABLE odd",
            b"CREATE TABLX odd",
            refusal::SCHEMA_UNUSABLE,
        ),
    ];
    for (statements, from, to, code) in cases {
        let folder = made(statements);
        lose(&folder, "damaged");
        assert_eq!(rewrite(&folder, from, to), 1);
        let rules = Few::new(&[("damaged", Rebuilt), ("odd", Judged)]);
        assert_eq!(
            refused(run(&folder, &rules)),
            (code.to_owned(), Some("odd".to_owned()))
        );
    }
}

#[test]
fn text_in_another_encoding_is_refused() {
    let folder = Folder::new();
    std::fs::create_dir_all(folder.store().parent().unwrap()).unwrap();
    Connection::open(folder.store())
        .unwrap()
        .execute_batch(
            "PRAGMA encoding = 'UTF-16le'; CREATE TABLE x (y); INSERT INTO x VALUES ('z');",
        )
        .unwrap();
    lose(&folder, "x");
    let end = run(&folder, &Few::new(&[("x", Rebuilt)]));
    assert_eq!(refused(end).0, refusal::UNKNOWN_ENCODING);
}

#[test]
fn an_unfinished_rollback_journal_is_refused() {
    let folder = made(MANY);
    lose(&folder, "things");
    std::fs::write(folder.0.join("store/store.db-journal"), [7; 600]).unwrap();
    let end = run(&folder, &Few::new(&[("things", Rebuilt)]));
    assert_eq!(refused(end).0, refusal::UNFINISHED_TRANSACTION);
}

#[test]
fn a_store_that_isnt_there_or_isnt_a_file_is_an_error() {
    let folder = Folder::new();
    let rules = Few::new(&[]);
    let missing = repair_sqlite(&descriptor(&folder.store()), &rules, &mut |_| {});
    assert!(matches!(missing, Err(StoreError::Io(_))), "{missing:?}");
    assert!(!folder.0.join("store").exists());
    let mut memory = descriptor(&folder.store());
    memory.backend = cortexkit_store::StorageBackend::Sqlite {
        path: ":memory:".into(),
    };
    assert!(repair_sqlite(&memory, &rules, &mut |_| {}).is_err());
}

#[test]
fn the_damaged_files_stay_as_they_are_while_the_program_decides() {
    thread_local! {
        static CALLS: Cell<u32> = const { Cell::new(0) };
    }
    struct Watching(std::path::PathBuf, Vec<u8>);
    impl RepairRules for Watching {
        fn tables(&self) -> &[TableRule] {
            RULES
        }
        fn settle(
            &self,
            tx: &Transaction<'_>,
            missing: &[Missing],
        ) -> Result<Settled, RepairRefusal> {
            CALLS.with(|calls| calls.set(calls.get() + 1));
            assert!(std::fs::read(&self.0).unwrap() == self.1);
            Rules.settle(tx, missing)
        }
    }
    let folder = fresh();
    lose(&folder, "messages");
    let rules = Watching(folder.store(), std::fs::read(folder.store()).unwrap());
    let mut steps = Vec::new();
    let mut counted_survey = false;
    let mut settling = Vec::new();
    let end = repair_sqlite(&descriptor(&folder.store()), &rules, &mut |step| {
        assert!(step.total_bytes == 0 || step.done_bytes <= step.total_bytes);
        if step.phase == RepairPhase::Checking && step.done_bytes >= 512 {
            counted_survey = true;
        }
        if step.phase == RepairPhase::Settling {
            settling.push((step, CALLS.with(Cell::get)));
        }
        if steps.last() != Some(&step.phase) {
            steps.push(step.phase);
        }
    })
    .unwrap();
    repaired(end);
    assert_eq!(CALLS.with(Cell::get), 1);
    assert!(counted_survey, "the tree survey should report page bytes");
    let (first, _) = settling.first().unwrap();
    let (last, _) = settling.last().unwrap();
    assert_eq!(first.done_bytes, 0);
    assert!(first.total_bytes > 0);
    assert_eq!(last.done_bytes, first.total_bytes);
    assert!(settling.windows(2).all(|pair| {
        let [(before, _), (after, _)] = pair else {
            unreachable!()
        };
        before.total_bytes == after.total_bytes && before.done_bytes < after.done_bytes
    }));
    assert!(
        settling.windows(2).any(|pair| {
            let [(before, 0), (after, 1)] = pair else {
                return false;
            };
            before.done_bytes > 0 && after.done_bytes < last.done_bytes
        }),
        "partial counts should bracket the decision"
    );
    assert_eq!(
        steps,
        [
            RepairPhase::Copying,
            RepairPhase::Checking,
            RepairPhase::Reading,
            RepairPhase::Indexing,
            RepairPhase::Settling,
            RepairPhase::Verifying,
            RepairPhase::Exchanging,
        ]
    );
}

#[test]
fn a_program_that_panics_while_it_decides_leaves_nothing_behind() {
    let folder = made(MANY);
    lose(&folder, "things");
    let before = std::fs::read(folder.store()).unwrap();
    let mut rules = Few::new(&[("things", Judged)]);
    rules.settle = |_, _| panic!("on purpose");
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&folder, &rules)));
    assert!(ended.is_err());
    assert!(std::fs::read(folder.store()).unwrap() == before);
    let left: Vec<_> = std::fs::read_dir(folder.store().parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "store.db" && !name.ends_with(".lease"))
        .collect();
    assert_eq!(left, [""; 0]);
}

#[test]
fn a_small_table_whose_only_page_changed_places_is_noticed() {
    // Every row of either page could stand in the other table.
    let folder = made(
        "CREATE TABLE small (id INTEGER PRIMARY KEY, name TEXT, content);
         INSERT INTO small VALUES (1, 'one', 'x');
         CREATE TABLE large (id INTEGER PRIMARY KEY, name TEXT, content);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
         INSERT INTO large SELECT i, 'name', 'some content' FROM n;",
    );
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let small = damager.pages_of("small", PageUse::Leaf)[0];
    // The second leaf, so that the row with the number 1 doesn't fit there.
    let large = damager.pages_of("large", PageUse::Leaf)[1];
    damager.swap(small, large).unwrap();
    let rules = Few::new(&[("small", Judged), ("large", Rebuilt)]);
    let report = repaired(run(&folder, &rules));
    let missing: Vec<_> = report
        .missing
        .iter()
        .map(|one| one.table.as_str())
        .collect();
    assert_eq!(missing, ["small", "large"]);
    assert_eq!(count(&folder.store(), "small"), 0);
}

#[test]
fn a_row_that_breaks_a_check_isnt_let_through() {
    let folder = made(
        "CREATE TABLE things (id INTEGER PRIMARY KEY, state TEXT CHECK (state <> 'off!'));
         INSERT INTO things VALUES (1, 'fine');
         CREATE TABLE other (id INTEGER PRIMARY KEY, x TEXT); INSERT INTO other VALUES (1, 'x');",
    );
    lose(&folder, "other");
    assert_eq!(rewrite(&folder, b"fine", b"off!"), 1);
    let rules = Few::new(&[("things", Judged), ("other", Rebuilt)]);
    assert_eq!(
        refused(run(&folder, &rules)),
        (refusal::TABLE_IN_DOUBT.into(), Some("things".into()))
    );
    // Nothing says which row it is, so all of them are made again.
    let rules = Few::new(&[("things", Rebuilt), ("other", Rebuilt)]);
    assert_eq!(repaired(run(&folder, &rules)).emptied, ["things", "other"]);
}

fn missing_rows_contain(report: &Repaired, table: &str, row: i64) -> bool {
    report
        .missing
        .iter()
        .find(|missing| missing.table == table)
        .is_some_and(|missing| missing.ranges.iter().any(|range| range.contains(row)))
}

#[test]
fn a_page_that_two_tables_claim_belongs_to_neither() {
    let folder = made(
        "CREATE TABLE short (id INTEGER PRIMARY KEY, name TEXT);
         CREATE TABLE long (id INTEGER PRIMARY KEY, name TEXT);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 4000)
         INSERT INTO long SELECT i, 'the name of a long one' FROM n;
         INSERT INTO short SELECT id, name FROM long WHERE id <= 2000;",
    );
    let damager = Damager::new(&folder.store(), 1).unwrap();
    // The last page of the shorter table is open towards larger numbers, so the
    // other table's last page fits there, and neither has an index to ask.
    let inner = damager.pages_of("short", PageUse::Inner)[0];
    let own = damager.pages_of("short", PageUse::Leaf).pop().unwrap();
    let other = damager.pages_of("long", PageUse::Leaf).pop().unwrap();
    let mut page = damager.read(inner).unwrap();
    assert_eq!(
        page[8..12],
        own.to_be_bytes(),
        "the test needs the last leaf"
    );
    page[8..12].copy_from_slice(&other.to_be_bytes());
    damager.write(inner, &page).unwrap();

    let rules = Few::new(&[("short", Judged), ("long", Judged)]);
    let report = repaired(run(&folder, &rules));
    assert!(missing_rows_contain(&report, "short", 2000), "{report:?}");
    assert!(missing_rows_contain(&report, "long", 4000), "{report:?}");
    assert!(count(&folder.store(), "short") < 2000);
    assert!(count(&folder.store(), "short WHERE id > 2000") == 0);
}

#[test]
fn a_page_that_is_too_far_up_in_its_tree_is_noticed() {
    // Small pages make a tree of three levels from a few rows.
    let folder = Folder::new();
    std::fs::create_dir_all(folder.store().parent().unwrap()).unwrap();
    Connection::open(folder.store())
        .unwrap()
        .execute_batch(
            "PRAGMA page_size = 512;
             CREATE TABLE things (id INTEGER PRIMARY KEY, name TEXT);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 6000)
             INSERT INTO things SELECT i, 'the name of a thing' FROM n;",
        )
        .unwrap();
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    let damager = Damager::new(&folder.store(), 1).unwrap();
    let right = |page: u32| {
        let content = damager.read(page).unwrap();
        u32::from_be_bytes([content[8], content[9], content[10], content[11]])
    };
    // The root's last child is replaced by that child's own last child: the
    // numbers fit, and nothing else claims the page.
    let root: u32 = Connection::open(folder.store())
        .unwrap()
        .query_row(
            "SELECT rootpage FROM sqlite_schema WHERE name = 'things'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let below = right(right(root));
    assert!(damager.pages_of("things", PageUse::Leaf).contains(&below));
    let mut page = damager.read(root).unwrap();
    page[8..12].copy_from_slice(&below.to_be_bytes());
    damager.write(root, &page).unwrap();

    let report = repaired(run(&folder, &Few::new(&[("things", Judged)])));
    let conn = Connection::open(folder.store()).unwrap();
    let mut gone = 0;
    for row in 1..=6000 {
        let there: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM things WHERE id = ?1)",
                [row],
                |row| row.get(0),
            )
            .unwrap();
        if !there {
            gone += 1;
            assert!(missing_rows_contain(&report, "things", row), "row {row}");
        }
    }
    assert!(gone > 0);
}
