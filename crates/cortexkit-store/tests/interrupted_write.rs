#![cfg(feature = "sqlite")]
//! What a closure leaves behind when it fails or panics inside a transaction that
//! it began itself.

use cortexkit_store::{open_sqlite, Isolation, SqliteStore, StorageBackend, StorageDescriptor};
use rusqlite::Connection;
use std::{
    fs,
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

struct TestDb(PathBuf);

impl TestDb {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "cortexkit-store-interrupted-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let db = Self(root);
        db.open()
            .with_conn(|conn| conn.execute_batch("CREATE TABLE note (id INTEGER)"))
            .unwrap();
        db
    }

    fn open(&self) -> SqliteStore {
        open_sqlite(&StorageDescriptor {
            module_id: "interrupted-tests".into(),
            storage_namespace: "main".into(),
            isolation: Isolation::Module,
            backend: StorageBackend::Sqlite {
                path: self.0.join("store.db").to_string_lossy().into_owned(),
            },
        })
        .unwrap()
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const LEFT_OPEN: &str = "SAVEPOINT interrupted; INSERT INTO note VALUES (1)";

fn notes(store: &SqliteStore) -> Vec<i64> {
    store
        .with_conn(|conn| {
            conn.prepare("SELECT id FROM note ORDER BY id")?
                .query_map([], |row| row.get(0))?
                .collect()
        })
        .unwrap()
}

/// The write after the interrupted one must still be there when the store is opened again.
fn later_writes_last(name: &str, interrupt: impl FnOnce(&SqliteStore)) {
    let db = TestDb::new(name);
    let store = db.open();
    interrupt(&store);
    store
        .with_conn(|conn| conn.execute("INSERT INTO note VALUES (2)", []))
        .unwrap();
    drop(store);
    assert_eq!(notes(&db.open()), [2]);
}

fn fail(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(LEFT_OPEN)?;
    conn.execute_batch("INSERT INTO no_such_table VALUES (1)")
}

#[test]
fn a_closure_that_fails_takes_its_open_transaction_back() {
    later_writes_last("fails", |store| {
        store.with_conn(fail).unwrap_err();
    });
    later_writes_last("fails-mut", |store| {
        store.with_conn_mut(|conn| fail(conn)).unwrap_err();
    });
}

#[test]
fn a_closure_that_panics_takes_its_open_transaction_back() {
    fn stop(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(LEFT_OPEN)?;
        panic!("interrupted while writing")
    }
    later_writes_last("panics", |store| {
        catch_unwind(AssertUnwindSafe(|| store.with_conn(stop))).unwrap_err();
    });
    later_writes_last("panics-mut", |store| {
        catch_unwind(AssertUnwindSafe(|| store.with_conn_mut(|conn| stop(conn)))).unwrap_err();
    });
}

#[test]
fn a_failure_leaves_the_transaction_of_an_earlier_call_alone() {
    let db = TestDb::new("earlier");
    let store = db.open();
    store
        .with_conn(|conn| conn.execute_batch("BEGIN; INSERT INTO note VALUES (1)"))
        .unwrap();
    store
        .with_conn(|conn| conn.execute_batch("INSERT INTO no_such_table VALUES (1)"))
        .unwrap_err();
    store
        .with_conn(|conn| conn.execute_batch("COMMIT"))
        .unwrap();
    assert_eq!(notes(&store), [1]);
}

#[test]
fn closing_a_store_rolls_back_while_the_hooks_are_still_there() {
    let db = TestDb::new("close");
    let store = db.open();
    let rollbacks = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&rollbacks);
    store
        .with_conn_mut(|conn| {
            conn.rollback_hook(Some(move || {
                seen.fetch_add(1, Ordering::SeqCst);
            }))?;
            conn.execute_batch(LEFT_OPEN)
        })
        .unwrap();
    drop(store);
    assert_eq!(rollbacks.load(Ordering::SeqCst), 1);
    assert_eq!(notes(&db.open()), [0i64; 0]);
}
