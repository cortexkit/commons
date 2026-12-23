#![cfg(feature = "sqlite")]

use cortexkit_store::{
    open_sqlite, Isolation, LeaseError, Migration, SqliteStore, StorageBackend, StorageDescriptor,
    StoreError,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

struct TestDb {
    root: PathBuf,
    descriptor: StorageDescriptor,
}

impl TestDb {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "cortexkit-store-errors-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            SEQ.fetch_add(1, Ordering::Relaxed),
        ));
        Self {
            descriptor: descriptor(&root.join("store.db")),
            root,
        }
    }

    fn path(&self) -> PathBuf {
        match &self.descriptor.backend {
            StorageBackend::Sqlite { path } => PathBuf::from(path),
            _ => unreachable!(),
        }
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn descriptor(path: &Path) -> StorageDescriptor {
    StorageDescriptor {
        module_id: "store-error-tests".into(),
        storage_namespace: "main".into(),
        isolation: Isolation::Module,
        backend: StorageBackend::Sqlite {
            path: path.to_string_lossy().into_owned(),
        },
    }
}

fn assert_damaged(error: &StoreError) {
    assert!(error.is_damaged(), "expected Damaged, got {error:?}");
    assert!(
        !error.is_storage_full(),
        "damage is not StorageFull: {error}"
    );
    let StoreError::Damaged(message) = error else {
        unreachable!()
    };
    assert_eq!(
        error.to_string(),
        format!("storage backend: {message}"),
        "Damaged must format like Backend"
    );
}

/// A closed, checkpointed store with `items` rows spanning many pages, plus its
/// page size. Nothing besides `cortexkit_owner`, `cortexkit_schema_version` and
/// `items` is in the schema, so pages 1-2 hold `sqlite_schema` and the owner row.
fn populated_store(db: &TestDb) -> (Vec<u8>, usize) {
    let store = open_sqlite(&db.descriptor).expect("open store");
    store
        .with_conn(|conn| {
            conn.execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, payload TEXT NOT NULL);",
            )?;
            for id in 0..200 {
                conn.execute(
                    "INSERT INTO items (id, payload) VALUES (?1, printf('%.1000d', ?1))",
                    [id],
                )?;
            }
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        })
        .expect("populate items");
    let page_size: i64 = store
        .with_conn(|conn| conn.pragma_query_value(None, "page_size", |row| row.get(0)))
        .expect("page size");
    let page_size = page_size as usize;
    drop(store);
    let bytes = fs::read(db.path()).expect("read closed database");
    assert!(bytes.len() > 20 * page_size, "fixture must span many pages");
    (bytes, page_size)
}

#[test]
fn non_database_bytes_give_damaged_on_open() {
    let db = TestDb::new();
    fs::create_dir_all(&db.root).unwrap();
    fs::write(db.path(), vec![b'x'; 8192]).unwrap();

    let error = open_sqlite(&db.descriptor)
        .err()
        .expect("non-database bytes must not open");
    assert_damaged(&error);
}

#[test]
fn truncated_database_gives_damaged_on_open() {
    let db = TestDb::new();
    let (bytes, _) = populated_store(&db);
    // Keep the SQLite magic header but cut off page 1 itself: SQLITE_CORRUPT.
    fs::write(db.path(), &bytes[..64]).unwrap();

    let error = open_sqlite(&db.descriptor)
        .err()
        .expect("truncated store must not open");
    assert_damaged(&error);
}

#[test]
fn truncated_or_overwritten_tail_gives_damaged_from_reads() {
    for overwrite_tail in [false, true] {
        let db = TestDb::new();
        let (mut bytes, page_size) = populated_store(&db);
        // Pages 1-2 (`sqlite_schema` and `cortexkit_owner`) stay intact, so the
        // open succeeds; the upper half of `items` is cut off or destroyed.
        let split = (bytes.len() / 2) / page_size * page_size;
        if overwrite_tail {
            bytes[split..].fill(0xff);
        } else {
            bytes.truncate(split);
            // Keep the in-header page count consistent with the truncated file
            // size so SQLite opens it and only fails when a query walks `items`
            // into the missing tail pages.
            let pages = (split / page_size) as u32;
            bytes[28..32].copy_from_slice(&pages.to_be_bytes());
        }
        fs::write(db.path(), &bytes).unwrap();

        let store = open_sqlite(&db.descriptor)
            .unwrap_or_else(|error| panic!("tail damage must not fail open: {error:?}"));
        assert_damaged(
            &store
                .with_read(|conn| {
                    conn.query_row("SELECT sum(length(payload)) FROM items", [], |row| {
                        row.get::<_, Option<i64>>(0)
                    })
                })
                .expect_err("pooled read over lost pages must fail"),
        );
        assert_damaged(
            &store
                .with_conn(|conn| {
                    conn.query_row("SELECT sum(length(payload)) FROM items", [], |row| {
                        row.get::<_, Option<i64>>(0)
                    })
                })
                .expect_err("writer read over lost pages must fail"),
        );

        let migrate_error = store
            .migrate(
                "repair",
                &[Migration {
                    version: 1,
                    statements: "DELETE FROM items WHERE id > 50;",
                }],
            )
            .expect_err("migration over damaged pages must fail");
        assert_damaged(&migrate_error);
        assert!(
            migrate_error.to_string().contains("migration"),
            "migration text must still name the migration: {migrate_error}"
        );
    }
}

#[test]
fn storage_full_during_migration_gives_storage_full_with_migration_text() {
    let db = TestDb::new();
    // First with no schema-version table yet: `cortexkit_schema_version` itself
    // cannot be created past the page limit.
    {
        let store = open_sqlite(&db.descriptor).expect("open store");
        limit_to_current_pages(&store);
        let error = store
            .migrate("full_ns", FULL_MIGRATION)
            .expect_err("migration must hit the page limit");
        drop(store);
        assert_full_migration(error);
    }

    // Then with the schema-version table already in place, so the limit is hit
    // inside a migration body (or while recording its version).
    {
        let store = open_sqlite(&db.descriptor).expect("reopen store");
        store.migrate("full_ns", &[]).expect("create version table");
        limit_to_current_pages(&store);
        let error = store
            .migrate("full_ns", FULL_MIGRATION)
            .expect_err("migration must hit the page limit");
        assert_full_migration(error);
        let recorded: i64 = store
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM cortexkit_schema_version WHERE namespace = 'full_ns'",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(
            recorded, 0,
            "a failed migration must not record its version"
        );
    }
}

const FULL_MIGRATION: &[Migration] = &[Migration {
    version: 1,
    statements: "CREATE TABLE big_rows (payload BLOB NOT NULL); \
                 INSERT INTO big_rows VALUES (randomblob(200000));",
}];

fn limit_to_current_pages(store: &SqliteStore) {
    store
        .with_conn(|conn| {
            let pages: u32 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
            let limit: u32 =
                conn.pragma_update_and_check(None, "max_page_count", pages, |row| row.get(0))?;
            assert_eq!(limit, pages, "database must not be allowed to grow");
            Ok(())
        })
        .expect("limit database to its current size");
}

fn assert_full_migration(error: StoreError) {
    assert!(
        error.is_storage_full(),
        "expected StorageFull, got {error:?}"
    );
    assert!(!error.is_damaged());
    let StoreError::StorageFull(message) = &error else {
        unreachable!()
    };
    assert_eq!(error.to_string(), format!("storage backend: {message}"));
    assert!(
        message.contains("migration"),
        "StorageFull text must still say it was a migration: {message}"
    );
}

#[test]
fn bad_sql_in_migration_still_gives_migration() {
    let db = TestDb::new();
    let store = open_sqlite(&db.descriptor).expect("open store");
    let error = store
        .migrate(
            "broken",
            &[Migration {
                version: 1,
                statements: "CREATE TABLE good (id INTEGER); THIS IS NOT SQL;",
            }],
        )
        .expect_err("invalid SQL must fail");
    assert!(
        matches!(&error, StoreError::Migration(message)
            if message.contains("namespace 'broken' migration 1")),
        "expected Migration naming the failed migration, got {error:?}"
    );
    assert!(!error.is_storage_full());
    assert!(!error.is_damaged());

    // The failed transaction rolled back and the store keeps working.
    store
        .migrate(
            "broken",
            &[Migration {
                version: 1,
                statements: "CREATE TABLE good (id INTEGER);",
            }],
        )
        .expect("valid retry succeeds");
}

#[test]
fn lease_error_is_exported_at_the_crate_root() {
    let db = TestDb::new();
    let _held = open_sqlite(&db.descriptor).expect("first open");
    // Naming `cortexkit_store::LeaseError` (imported above) is what this checks:
    // it is the exact payload type of `StoreError::Lease`.
    let error = open_sqlite(&db.descriptor)
        .err()
        .expect("second open refused");
    match error {
        StoreError::Lease(LeaseError::Held { .. }) => {}
        StoreError::Lease(other) => panic!("expected Held lease error, got {other:?}"),
        other => panic!("expected lease error, got {other:?}"),
    }
}
