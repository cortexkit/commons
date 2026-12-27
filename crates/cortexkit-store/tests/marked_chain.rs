//! An older program meets a database that a newer one migrated.
#![cfg(feature = "sqlite")]

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use cortexkit_store::{
    open_sqlite, HarmlessStep, Isolation, MarkedChain, Migration, StorageBackend,
    StorageDescriptor, StoreError,
};

const STEPS: &[Migration] = &[
    Migration {
        version: 1,
        statements: "CREATE TABLE messages (id INTEGER PRIMARY KEY, text TEXT NOT NULL);",
    },
    Migration {
        version: 2,
        statements: "CREATE TABLE drafts (id INTEGER PRIMARY KEY);",
    },
    Migration {
        version: 3,
        statements: "ALTER TABLE messages ADD COLUMN color TEXT;",
    },
    Migration {
        version: 4,
        statements: "ALTER TABLE messages RENAME COLUMN text TO body;",
    },
];

const fn harmless(version: u32) -> HarmlessStep {
    HarmlessStep {
        version,
        because: "older programs don't read it",
    }
}

const HARMLESS: &[HarmlessStep] = &[harmless(3)];

/// The program whose last step is `last`.
fn program(last: usize) -> MarkedChain<'static> {
    let known = HARMLESS.iter().filter(|step| step.version <= last as u32);
    MarkedChain::new(&STEPS[..last], &HARMLESS[..known.count()])
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cortexkit-marked-chain-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn descriptor(dir: &Path) -> StorageDescriptor {
    StorageDescriptor {
        module_id: "letters".into(),
        storage_namespace: "default".into(),
        isolation: Isolation::Module,
        backend: StorageBackend::Sqlite {
            path: dir.join("store.db").to_string_lossy().into_owned(),
        },
    }
}

#[test]
fn an_older_program_goes_on_after_a_harmless_step_and_refuses_after_another() {
    let dir = TempDir::new();
    let descriptor = descriptor(dir.path());
    let run = |last: usize| {
        let store = open_sqlite(&descriptor).unwrap();
        let outcome = store.migrate_marked("letters", program(last)).unwrap();
        let checked = store
            .with_conn(|conn| Ok(program(last).check(conn, "letters").unwrap()))
            .unwrap();
        assert_eq!(checked.migrated.recorded, outcome.migrated.recorded);
        assert_eq!(checked.needed, outcome.needed);
        outcome
    };
    assert_eq!(run(2).needed, Some(2));
    assert_eq!(run(3).needed, Some(2));

    let older = run(2);
    assert!(older.migrated.store_ahead() && older.can_serve());
    assert_eq!(older.cause("letters"), None);
    // The step before the last needed one isn't enough.
    assert!(!run(1).can_serve());

    assert_eq!(run(4).needed, Some(4));
    for last in [1, 2, 3] {
        let outcome = run(last);
        assert!(!outcome.can_serve(), "{last}");
        assert_eq!(outcome.cause("letters").unwrap().code, "database_newer");
        assert_eq!(outcome.needed, Some(4), "an older program changes nothing");
    }
}

#[test]
fn a_database_without_a_number_is_refused_until_a_marked_program_has_run() {
    let dir = TempDir::new();
    let store = open_sqlite(&descriptor(dir.path())).unwrap();
    store.migrate("letters", &STEPS[..3]).unwrap();
    let older = store.migrate_marked("letters", program(2)).unwrap();
    assert_eq!((older.needed, older.can_serve()), (None, false));

    // Nothing is left to migrate, and the number is written nevertheless.
    assert_eq!(
        store.migrate_marked("letters", program(3)).unwrap().needed,
        Some(2)
    );
    assert!(store
        .migrate_marked("letters", program(2))
        .unwrap()
        .can_serve());
}

#[test]
fn the_outcome_counts_the_steps_that_this_run_made() {
    let dir = TempDir::new();
    let store = open_sqlite(&descriptor(dir.path())).unwrap();
    let applied = |last| {
        let outcome = store.migrate_marked("letters", program(last)).unwrap();
        outcome.migrated.applied
    };
    assert_eq!(
        [applied(2), applied(2), applied(4), applied(3)],
        [2, 0, 2, 0]
    );
}

#[test]
fn a_step_that_nobody_marked_counts_as_needed() {
    let dir = TempDir::new();
    let store = open_sqlite(&descriptor(dir.path())).unwrap();
    store.migrate_marked("letters", program(2)).unwrap();
    store.migrate("letters", &STEPS[..3]).unwrap();
    let older = store.migrate_marked("letters", program(2)).unwrap();
    assert_eq!((older.needed, older.can_serve()), (Some(3), false));
}

#[test]
fn the_number_changes_only_together_with_its_step() {
    let dir = TempDir::new();
    let store = open_sqlite(&descriptor(dir.path())).unwrap();
    store.migrate_marked("letters", program(2)).unwrap();
    let broken = [
        STEPS[0],
        STEPS[1],
        Migration {
            version: 3,
            statements: "CREATE TABLE later (id INTEGER); SELECT nothing FROM nowhere;",
        },
    ];
    assert!(store
        .migrate_marked("letters", MarkedChain::new(&broken, &[]))
        .is_err());
    let after = store
        .with_conn(|conn| Ok(program(2).check(conn, "letters").unwrap()))
        .unwrap();
    assert_eq!((after.migrated.recorded, after.needed), (2, Some(2)));
}

#[test]
fn chains_in_one_database_have_a_number_each() {
    let dir = TempDir::new();
    let store = open_sqlite(&descriptor(dir.path())).unwrap();
    const OTHER: &[Migration] = &[Migration {
        version: 7,
        statements: "CREATE TABLE stamps (id INTEGER PRIMARY KEY);",
    }];
    let other = MarkedChain::new(OTHER, &[]);
    assert_eq!(
        store.migrate_marked("stamps", other).unwrap().needed,
        Some(7)
    );
    assert_eq!(
        store.migrate_marked("letters", program(3)).unwrap().needed,
        Some(2)
    );
    assert_eq!((other.needed(), program(3).needed()), (7, 2));
}

/// A module can run its oldest steps in another way and mark only the rest.
#[test]
fn what_came_before_a_chain_counts_as_needed() {
    let dir = TempDir::new();
    let store = open_sqlite(&descriptor(dir.path())).unwrap();
    store.migrate("letters", &STEPS[..2]).unwrap();
    let rest = MarkedChain::new(&STEPS[2..3], HARMLESS);
    let outcome = store.migrate_marked("letters", rest).unwrap();
    assert_eq!((outcome.needed, rest.needed()), (Some(2), 2));
    assert!(store
        .migrate_marked("letters", program(2))
        .unwrap()
        .can_serve());
    assert_eq!(MarkedChain::new(&STEPS[..1], &[harmless(1)]).needed(), 0);
}

#[test]
fn a_mark_without_its_step_or_without_a_reason_is_refused() {
    let dir = TempDir::new();
    let store = open_sqlite(&descriptor(dir.path())).unwrap();
    let silent = HarmlessStep {
        version: 2,
        because: " ",
    };
    for wrong in [harmless(9), silent] {
        let error = store
            .migrate_marked("letters", MarkedChain::new(STEPS, &[wrong]))
            .unwrap_err();
        assert!(matches!(error, StoreError::Migration(_)), "{error}");
    }
    let nothing = store
        .with_conn(|conn| Ok(program(1).check(conn, "letters").unwrap()))
        .unwrap();
    assert_eq!(nothing.migrated.recorded, 0);
}

#[test]
fn a_read_only_connection_can_ask() {
    let dir = TempDir::new();
    let store = open_sqlite(&descriptor(dir.path())).unwrap();
    store.migrate_marked("letters", program(3)).unwrap();
    let conn = rusqlite::Connection::open_with_flags(
        dir.path().join("store.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert!(program(2).check(&conn, "letters").unwrap().can_serve());
    assert!(!program(1).check(&conn, "letters").unwrap().can_serve());
    // A number that can't be read is an error, never a yes.
    store
        .with_conn(|conn| conn.execute("UPDATE cortexkit_schema_needed SET version = 'soon'", []))
        .unwrap();
    assert!(program(2).check(&conn, "letters").is_err());
}
