#![cfg(feature = "sqlite")]

use cortexkit_store::{
    open_sqlite, sqlite_error_is_damaged, sqlite_error_is_storage_full, Isolation, LeaseError,
    Migration, SqliteStore, StorageBackend, StorageDescriptor, StoreError,
};
use rusqlite::ffi;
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

/// A repair needs the log of a damaged database as it was, so closing the store
/// must not write it into the database.
#[test]
fn a_store_that_met_damage_leaves_its_log_alone_when_it_closes() {
    const WALK: &str = "SELECT sum(length(payload)) FROM items";
    type Call = fn(&SqliteStore) -> Result<Option<i64>, StoreError>;
    let calls: [(&str, Option<Call>); 6] = [
        (
            "with_read",
            Some(|store| store.with_read(|conn| conn.query_row(WALK, [], |row| row.get(0)))),
        ),
        (
            "with_conn",
            Some(|store| store.with_conn(|conn| conn.query_row(WALK, [], |row| row.get(0)))),
        ),
        (
            "with_conn_mut",
            Some(|store| store.with_conn_mut(|conn| conn.query_row(WALK, [], |row| row.get(0)))),
        ),
        (
            "with_conn_fenced",
            Some(|store| store.with_conn_fenced(|conn| conn.query_row(WALK, [], |row| row.get(0)))),
        ),
        (
            "migrate",
            Some(|store| {
                let statements = "DELETE FROM items WHERE id > 50;";
                store
                    .migrate(
                        "repair",
                        &[Migration {
                            version: 1,
                            statements,
                        }],
                    )
                    .map(|_| None)
            }),
        ),
        ("nothing", None),
    ];
    for (name, call) in calls {
        for told in [false, true] {
            let db = TestDb::new();
            let (mut bytes, page_size) = populated_store(&db);
            let split = (bytes.len() / 2) / page_size * page_size;
            bytes[split..].fill(0xff);
            fs::write(db.path(), &bytes).unwrap();

            let store = open_sqlite(&db.descriptor).expect("the damage isn't met at open");
            store
                .with_conn(|conn| conn.execute("CREATE TABLE later (id INTEGER)", []))
                .expect("write to the log");
            if let Some(call) = call {
                assert_damaged(&call(&store).expect_err(name));
            } else if told {
                store.keep_log_at_close();
            }
            let log = db.root.join("store.db-wal");
            let before = (fs::read(db.path()).unwrap(), fs::read(&log).unwrap());
            drop(store);
            if call.is_none() && !told {
                assert!(!log.exists(), "without damage the log is written back");
                continue;
            }
            let after = (fs::read(db.path()).unwrap(), fs::read(&log).unwrap());
            assert!(before.0 == after.0, "{name}: the database changed");
            assert!(before.1 == after.1, "{name}: the log changed");
        }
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

/// Maps a `rusqlite::Error` through the store's public error boundary so its
/// `StoreError` answers can be compared with the borrowed-error predicates.
fn store_error_from(store: &SqliteStore, error: rusqlite::Error) -> StoreError {
    store
        .with_conn(|_| Err::<(), rusqlite::Error>(error))
        .expect_err("closure returns the given error")
}

#[test]
fn sqlite_error_predicates_match_store_error_classification() {
    let db = TestDb::new();
    let store = open_sqlite(&db.descriptor).expect("open store");

    let mut codes: Vec<i32> = (0..=28).collect();
    codes.extend([
        ffi::SQLITE_CORRUPT_VTAB,
        ffi::SQLITE_CORRUPT_SEQUENCE,
        ffi::SQLITE_CORRUPT_INDEX,
        ffi::SQLITE_BUSY_RECOVERY,
        ffi::SQLITE_BUSY_SNAPSHOT,
        ffi::SQLITE_BUSY_TIMEOUT,
        ffi::SQLITE_IOERR_READ,
        ffi::SQLITE_IOERR_SHORT_READ,
        ffi::SQLITE_IOERR_WRITE,
        ffi::SQLITE_IOERR_FSYNC,
        ffi::SQLITE_IOERR_CORRUPTFS,
        ffi::SQLITE_CONSTRAINT_CHECK,
        ffi::SQLITE_CONSTRAINT_FOREIGNKEY,
        ffi::SQLITE_CONSTRAINT_NOTNULL,
        ffi::SQLITE_CONSTRAINT_UNIQUE,
        ffi::SQLITE_READONLY_CANTLOCK,
        ffi::SQLITE_READONLY_ROLLBACK,
        ffi::SQLITE_READONLY_DBMOVED,
        ffi::SQLITE_CANTOPEN_ISDIR,
        // Arbitrary extended codes above FULL and CORRUPT also classify by primary code.
        ffi::SQLITE_FULL + (0x40 << 8),
        ffi::SQLITE_CORRUPT + (0x40 << 8),
    ]);

    for code in codes {
        let error = rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
        let full = sqlite_error_is_storage_full(&error);
        let damaged = sqlite_error_is_damaged(&error);

        let primary = code & 0xff;
        assert_eq!(
            full,
            primary == ffi::SQLITE_FULL,
            "storage full for code {code}"
        );
        assert_eq!(
            damaged,
            primary == ffi::SQLITE_CORRUPT || primary == ffi::SQLITE_NOTADB,
            "damaged for code {code}"
        );
        assert!(!(full && damaged), "never both for code {code}");

        // `error` is still alive after borrowing and moves into `StoreError` mapping.
        let mapped = store_error_from(&store, error);
        assert_eq!(mapped.is_storage_full(), full, "code {code}: {mapped:?}");
        assert_eq!(mapped.is_damaged(), damaged, "code {code}: {mapped:?}");
    }
}

#[test]
fn sqlite_error_predicates_use_codes_not_message_text() {
    let db = TestDb::new();
    let store = open_sqlite(&db.descriptor).expect("open store");

    let non_sqlite_errors = [
        rusqlite::Error::QueryReturnedNoRows,
        rusqlite::Error::ExecuteReturnedResults,
        rusqlite::Error::IntegralValueOutOfRange(0, i64::MAX),
        rusqlite::Error::InvalidParameterName("full corrupt notadb".into()),
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(
            "SQLITE_FULL: database or disk is full; database disk image is malformed",
        ))),
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Blob,
            Box::new(std::io::Error::other(
                "SQLITE_NOTADB SQLITE_CORRUPT database is full",
            )),
        ),
        rusqlite::Error::SqlInputError {
            error: ffi::Error::new(ffi::SQLITE_ERROR),
            msg: "SQLITE_CORRUPT database disk image is malformed".into(),
            sql: "NOT SQL".into(),
            offset: 0,
        },
    ];
    for error in non_sqlite_errors {
        assert!(!sqlite_error_is_storage_full(&error), "{error:?}");
        assert!(!sqlite_error_is_damaged(&error), "{error:?}");
        let mapped = store_error_from(&store, error);
        assert!(!mapped.is_storage_full(), "{mapped:?}");
        assert!(!mapped.is_damaged(), "{mapped:?}");
    }

    // Even with a SQLite code attached, misleading message text does not win.
    for (code, text) in [
        (
            ffi::SQLITE_BUSY,
            "SQLITE_FULL database or disk is full, database disk image is malformed",
        ),
        (
            ffi::SQLITE_IOERR_CORRUPTFS,
            "database disk image is malformed: database or disk is full",
        ),
    ] {
        let error = rusqlite::Error::SqliteFailure(ffi::Error::new(code), Some(text.to_owned()));
        assert!(!sqlite_error_is_storage_full(&error), "code {code}");
        assert!(!sqlite_error_is_damaged(&error), "code {code}");
        let mapped = store_error_from(&store, error);
        assert!(!mapped.is_storage_full(), "code {code}: {mapped:?}");
        assert!(!mapped.is_damaged(), "code {code}: {mapped:?}");
    }
}

#[test]
fn sqlite_error_predicates_classify_real_caller_errors() {
    // A file that is not a database fails a plain query with SQLITE_NOTADB.
    let bad_db = TestDb::new();
    fs::create_dir_all(&bad_db.root).unwrap();
    fs::write(bad_db.path(), vec![b'x'; 8192]).unwrap();
    let conn = rusqlite::Connection::open(bad_db.path()).unwrap();
    let error = conn
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
            row.get::<_, i64>(0)
        })
        .expect_err("query over non-database bytes fails");
    assert!(sqlite_error_is_damaged(&error), "{error:?}");
    assert!(!sqlite_error_is_storage_full(&error), "{error:?}");
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::NotADatabase)
    );
    drop(conn);

    // A write past the page limit on a plain caller connection fails with SQLITE_FULL.
    let full_db = TestDb::new();
    fs::create_dir_all(&full_db.root).unwrap();
    let conn = rusqlite::Connection::open(full_db.path()).unwrap();
    conn.execute_batch("CREATE TABLE u (id INTEGER PRIMARY KEY, payload BLOB);")
        .unwrap();
    conn.execute("INSERT INTO u (id) VALUES (1)", []).unwrap();

    // An ordinary constraint failure is neither full storage nor damage.
    let error = conn
        .execute("INSERT INTO u (id) VALUES (1)", [])
        .expect_err("duplicate primary key fails");
    assert!(!sqlite_error_is_storage_full(&error), "{error:?}");
    assert!(!sqlite_error_is_damaged(&error), "{error:?}");

    let pages: u32 = conn
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .unwrap();
    let limit: u32 = conn
        .pragma_update_and_check(None, "max_page_count", pages, |row| row.get(0))
        .unwrap();
    assert_eq!(limit, pages);

    let error = conn
        .execute(
            "INSERT INTO u (id, payload) VALUES (2, randomblob(200000))",
            [],
        )
        .expect_err("insert past max_page_count fails");
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DiskFull)
    );
    assert!(sqlite_error_is_storage_full(&error), "{error:?}");
    assert!(!sqlite_error_is_damaged(&error), "{error:?}");
}
