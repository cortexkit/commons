#![cfg(feature = "sqlite")]

use cortexkit_store::{
    acquire_store_lease, open_sqlite, open_sqlite_with, prepare_sqlite_connection, Isolation,
    Migration, SqliteOpenOptions, StorageBackend, StorageDescriptor, StoreError,
};
use rusqlite::{Connection, ErrorCode};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct TestDb {
    root: PathBuf,
    descriptor: StorageDescriptor,
}

impl TestDb {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "cortexkit-store-prepare-{}-{}-{}",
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
        module_id: "prepare-tests".into(),
        storage_namespace: "main".into(),
        isolation: Isolation::Module,
        backend: StorageBackend::Sqlite {
            path: path.to_string_lossy().into_owned(),
        },
    }
}

const SCHEMA: &[Migration] = &[Migration {
    version: 1,
    statements: "CREATE TABLE parents (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\
                 CREATE TABLE children (\
                     id INTEGER PRIMARY KEY, \
                     parent_id INTEGER NOT NULL REFERENCES parents(id), \
                     value TEXT NOT NULL\
                 );\
                 INSERT INTO parents (id, name) VALUES (1, 'first');",
}];

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn lease_files(dir: &Path) -> Vec<PathBuf> {
    let mut leases: Vec<_> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "lease"))
                .collect()
        })
        .unwrap_or_default();
    leases.sort();
    leases
}

fn pragma_i64(conn: &Connection, name: &str) -> rusqlite::Result<i64> {
    conn.pragma_query_value(None, name, |row| row.get(0))
}

/// `(busy_timeout, foreign_keys, fullfsync, checkpoint_fullfsync)`.
fn connection_settings(conn: &Connection) -> rusqlite::Result<(i64, i64, i64, i64)> {
    Ok((
        pragma_i64(conn, "busy_timeout")?,
        pragma_i64(conn, "foreign_keys")?,
        pragma_i64(conn, "fullfsync")?,
        pragma_i64(conn, "checkpoint_fullfsync")?,
    ))
}

fn expected_apple_flush() -> i64 {
    i64::from(cfg!(target_vendor = "apple"))
}

#[test]
fn prepared_connection_matches_store_writer_and_writes_safely() {
    let db = TestDb::new();
    let store = open_sqlite(&db.descriptor).expect("open store");
    store.migrate("main", SCHEMA).expect("migrate store");

    let store_settings = store
        .with_conn(connection_settings)
        .expect("store writer settings");
    assert_eq!(
        store_settings,
        (5000, 1, expected_apple_flush(), expected_apple_flush()),
        "default store writer settings"
    );

    // Start from settings that differ from the store writer's.
    let conn = Connection::open(db.path()).expect("open caller connection");
    conn.busy_timeout(Duration::from_millis(123)).unwrap();
    conn.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(connection_settings(&conn).unwrap(), (123, 0, 0, 0));

    prepare_sqlite_connection(&conn).expect("prepare caller connection");
    assert_eq!(
        connection_settings(&conn).unwrap(),
        store_settings,
        "prepared connection must match the store writer's settings"
    );

    // The prepared connection can write and checkpoint beside the live store, and
    // its writes enforce foreign keys like the store writer's.
    conn.execute("INSERT INTO parents (id, name) VALUES (2, 'second')", [])
        .expect("insert parent on second connection");
    let orphan = conn
        .execute(
            "INSERT INTO children (parent_id, value) VALUES (999, 'orphan')",
            [],
        )
        .expect_err("foreign_keys must reject an orphan row");
    assert_eq!(
        orphan.sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    conn.execute(
        "INSERT INTO children (parent_id, value) VALUES (2, 'child')",
        [],
    )
    .expect("insert child on second connection");

    let (busy, log_frames, checkpointed): (i64, i64, i64) = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .expect("checkpoint on second connection");
    assert_eq!(busy, 0, "checkpoint must not report busy");
    assert_eq!(log_frames, checkpointed);

    let children: i64 = store
        .with_conn(|c| c.query_row("SELECT count(*) FROM children", [], |row| row.get(0)))
        .expect("read child count through store");
    assert_eq!(children, 1, "store sees only the valid committed child row");
}

#[test]
fn open_sqlite_with_keeps_configured_timeout_alongside_prepared_defaults() {
    let db = TestDb::new();
    let options = SqliteOpenOptions {
        busy_timeout: Duration::from_millis(321),
        ..SqliteOpenOptions::default()
    };
    let store = open_sqlite_with(&db.descriptor, options).expect("open store with options");
    assert_eq!(
        store.with_conn(connection_settings).unwrap(),
        (321, 1, expected_apple_flush(), expected_apple_flush()),
        "custom store busy_timeout still wins"
    );

    let conn = Connection::open(db.path()).unwrap();
    prepare_sqlite_connection(&conn).unwrap();
    conn.busy_timeout(options.busy_timeout).unwrap();
    assert_eq!(
        connection_settings(&conn).unwrap(),
        store.with_conn(connection_settings).unwrap(),
        "caller can override the timeout after prepare to match a custom store"
    );
}

#[test]
fn prepare_leaves_journal_mode_unchanged() {
    let db = TestDb::new();
    fs::create_dir_all(&db.root).unwrap();

    // A rollback-journal database stays in rollback mode.
    let rollback = Connection::open(db.path()).unwrap();
    rollback
        .execute_batch("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1);")
        .unwrap();
    let mode: String = rollback
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    prepare_sqlite_connection(&rollback).unwrap();
    let mode: String = rollback
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(
        mode, "delete",
        "prepare must not switch journal mode to WAL"
    );
    drop(rollback);

    // A store's WAL database stays in WAL mode.
    let store = open_sqlite(&db.descriptor).unwrap();
    let second = Connection::open(db.path()).unwrap();
    prepare_sqlite_connection(&second).unwrap();
    let mode: String = second
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    drop(second);
    drop(store);
}

type SchemaAndVersions = (Vec<String>, Vec<(String, i64)>);

fn schema_and_versions(conn: &Connection) -> rusqlite::Result<SchemaAndVersions> {
    let mut stmt = conn.prepare("SELECT name FROM sqlite_schema ORDER BY name")?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut stmt = conn.prepare(
        "SELECT namespace, version FROM cortexkit_schema_version ORDER BY namespace, version",
    )?;
    let versions = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((names, versions))
}

#[test]
fn prepare_does_not_migrate_or_touch_database_files() {
    let db = TestDb::new();
    fs::create_dir_all(&db.root).unwrap();

    // Fresh empty database: prepare writes nothing at all.
    let fresh = Connection::open(db.path()).unwrap();
    prepare_sqlite_connection(&fresh).unwrap();
    let tables: i64 = fresh
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tables, 0, "prepare must not create any tables");
    assert_eq!(
        fs::metadata(db.path()).unwrap().len(),
        0,
        "file stays empty"
    );
    assert!(!sidecar(&db.path(), "-wal").exists(), "no WAL file created");
    assert!(!sidecar(&db.path(), "-shm").exists(), "no SHM file created");
    assert!(lease_files(&db.root).is_empty(), "no lease file created");
    drop(fresh);

    // Already migrated store: schema and recorded versions stay identical.
    let store = open_sqlite(&db.descriptor).unwrap();
    store.migrate("main", SCHEMA).unwrap();
    let before = store.with_conn(schema_and_versions).unwrap();
    let conn = Connection::open(db.path()).unwrap();
    prepare_sqlite_connection(&conn).unwrap();
    assert_eq!(schema_and_versions(&conn).unwrap(), before);
    assert_eq!(store.with_conn(schema_and_versions).unwrap(), before);
}

#[test]
fn prepare_neither_takes_nor_disturbs_the_lease() {
    let db = TestDb::new();
    fs::create_dir_all(&db.root).unwrap();

    // With no store open, prepare touches no lease file and leaves the first
    // lease acquisition at epoch 1.
    let conn = Connection::open(db.path()).unwrap();
    prepare_sqlite_connection(&conn).unwrap();
    assert!(lease_files(&db.root).is_empty());
    let lease = acquire_store_lease(&db.descriptor).expect("acquire lease after prepare");
    let first_lease_epoch = lease.epoch();
    assert_eq!(
        first_lease_epoch, 1,
        "first lease acquire starts at epoch 1"
    );

    // While someone else holds the lease, prepare still succeeds and leaves that
    // lease held.
    prepare_sqlite_connection(&conn).unwrap();
    assert!(matches!(
        acquire_store_lease(&db.descriptor),
        Err(StoreError::Lease(_))
    ));
    drop(lease);

    // Same check against a live store holding its lease. Only open_sqlite's own
    // acquire after the first lease dropped bumps the epoch from 1 to 2.
    let store = open_sqlite(&db.descriptor).expect("open live store");
    assert_eq!(store.epoch(), first_lease_epoch + 1);
    let second = Connection::open(db.path()).unwrap();
    prepare_sqlite_connection(&second).expect("prepare beside live store");
    assert!(matches!(
        open_sqlite(&db.descriptor),
        Err(StoreError::Lease(_))
    ));
    assert_eq!(store.epoch(), first_lease_epoch + 1);
}

/// Whether the store's files on disk still hold `text`.
fn on_disk(path: &Path, text: &str) -> bool {
    ["", "-wal"].iter().any(|suffix| {
        fs::read(sidecar(path, suffix)).is_ok_and(|bytes| {
            bytes
                .windows(text.len())
                .any(|window| window == text.as_bytes())
        })
    })
}

#[test]
fn deleted_text_is_gone_from_the_file() {
    const KEPT: &str = "a sentence that stays";
    const DELETED: &str = "a sentence that somebody deleted";
    let own_connection = |path: &Path| {
        let conn = Connection::open(path).unwrap();
        prepare_sqlite_connection(&conn).unwrap();
        conn
    };
    for through_the_store in [true, false] {
        let db = TestDb::new();
        let store = open_sqlite(&db.descriptor).unwrap();
        store.migrate("main", SCHEMA).unwrap();
        let insert = "INSERT INTO parents (id, name) VALUES (?1, ?2)";
        store
            .with_conn(|conn| {
                for id in 2..12 {
                    let name = if id % 2 == 0 { KEPT } else { DELETED };
                    conn.execute(insert, rusqlite::params![id, name])?;
                }
                Ok(())
            })
            .unwrap();
        let checkpoint = "PRAGMA wal_checkpoint(TRUNCATE)";
        let conn = own_connection(&db.path());
        conn.query_row(checkpoint, [], |_| Ok(())).unwrap();
        assert!(on_disk(&db.path(), DELETED), "the text was never written");

        let delete = "DELETE FROM parents WHERE name = ?1";
        if through_the_store {
            store
                .with_conn(|conn| conn.execute(delete, [DELETED]))
                .unwrap();
        } else {
            conn.execute(delete, [DELETED]).unwrap();
        }
        conn.query_row(checkpoint, [], |_| Ok(())).unwrap();
        assert!(on_disk(&db.path(), KEPT));
        assert!(
            !on_disk(&db.path(), DELETED),
            "deleted text is still in the file (through the store: {through_the_store})"
        );
    }
}
