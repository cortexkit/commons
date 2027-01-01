//! A write-ahead log whose database file is missing or empty.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
};

use cortexkit_store::{open_sqlite, Isolation, StorageBackend, StorageDescriptor};
use rusqlite::{config::DbConfig, Connection};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "cortexkit-store-log-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn store(&self) -> PathBuf {
        self.0.join("store.db")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn descriptor(path: &Path) -> StorageDescriptor {
    StorageDescriptor {
        module_id: "sample".into(),
        storage_namespace: "default".into(),
        backend: StorageBackend::Sqlite {
            path: path.to_string_lossy().into_owned(),
        },
        isolation: Isolation::Module,
    }
}

/// A store whose newest commit is only in its `-wal`, as a killed process leaves
/// it.
fn killed() -> Folder {
    let folder = Folder::new();
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    let conn = Connection::open(folder.store()).unwrap();
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .unwrap();
    conn.execute_batch("CREATE TABLE kept (x); INSERT INTO kept VALUES (7)")
        .unwrap();
    drop(conn);
    assert!(folder.0.join("store.db-wal").metadata().unwrap().len() > 4096);
    folder
}

#[test]
fn a_log_without_its_database_isnt_thrown_away() {
    let losses: [fn(&Path); 3] = [
        |store| std::fs::remove_file(store).unwrap(),
        |store| std::fs::write(store, "").unwrap(),
        // Except on Windows, SQLite takes a file of one byte for an empty one.
        |store| std::fs::write(store, "S").unwrap(),
    ];
    for lose in losses {
        let folder = killed();
        let wal = folder.0.join("store.db-wal");
        let before = std::fs::read(&wal).unwrap();
        lose(&folder.store());
        let there = folder.store().exists();
        let error = open_sqlite(&descriptor(&folder.store()))
            .map(drop)
            .unwrap_err();
        assert!(error.is_damaged(), "{error:?}");
        assert_eq!(folder.store().exists(), there);
        assert!(std::fs::read(&wal).unwrap() == before);
        // Without the log, it is an ordinary new store. Only on Windows is a
        // file of one byte a damaged one.
        std::fs::remove_file(&wal).unwrap();
        let is_byte = std::fs::metadata(folder.store()).is_ok_and(|file| file.len() == 1);
        if !(cfg!(windows) && is_byte) {
            drop(open_sqlite(&descriptor(&folder.store())).unwrap());
        }
    }
}

#[test]
fn a_log_that_holds_nothing_doesnt_keep_a_new_store_closed() {
    for len in [0, 32] {
        let folder = Folder::new();
        std::fs::write(folder.0.join("store.db-wal"), vec![1; len]).unwrap();
        drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    }
}

/// SQLite reads the log beside a file that isn't empty, so it reports what is
/// missing by itself. It never begins an empty database there.
#[test]
fn a_database_that_was_cut_keeps_its_log() {
    for len in [2, 100, 511, 512, 4096] {
        let folder = killed();
        let whole = std::fs::read(folder.store()).unwrap();
        std::fs::write(folder.store(), &whole[..len.min(whole.len())]).unwrap();
        let read = |path: &Path| -> rusqlite::Result<i64> {
            Connection::open(path)?.query_row("SELECT x FROM kept", [], |row| row.get(0))
        };
        match open_sqlite(&descriptor(&folder.store())) {
            // The log has every page that is needed.
            Ok(store) => {
                drop(store);
                assert_eq!(read(&folder.store()), Ok(7), "{len}");
            }
            Err(error) => {
                assert!(error.is_damaged(), "{len}: {error:?}");
                assert!(folder.0.join("store.db-wal").exists(), "{len}");
            }
        }
    }
}

/// Which files a killed first open can leave: every state between two steps of
/// SQLite's statements.
#[test]
fn a_first_open_that_was_killed_opens_again() {
    type State = BTreeMap<&'static str, Vec<u8>>;
    let names = ["store.db", "store.db-wal", "store.db-journal"];
    for statements in [
        // What this crate does with a new store.
        &[
            "BEGIN IMMEDIATE; CREATE TABLE owner (id INTEGER PRIMARY KEY, name TEXT); \
             INSERT INTO owner VALUES (1, 'x'); COMMIT;",
            "PRAGMA journal_mode = WAL",
            "CREATE TABLE first (x); INSERT INTO first VALUES (1);",
        ][..],
        // A program that turns an empty file to a log at once.
        &[
            "PRAGMA journal_mode = WAL",
            "CREATE TABLE first (x); INSERT INTO first VALUES (1);",
            "PRAGMA wal_checkpoint(TRUNCATE)",
            "INSERT INTO first VALUES (2)",
        ],
    ] {
        let folder = Folder::new();
        let states: Arc<Mutex<Vec<State>>> = Arc::default();
        let path = folder.0.clone();
        let look = {
            let states = Arc::clone(&states);
            move || {
                let state: State = names
                    .iter()
                    .filter_map(|name| Some((*name, std::fs::read(path.join(name)).ok()?)))
                    .collect();
                let mut states = states.lock().unwrap();
                if !states.contains(&state) {
                    states.push(state);
                }
            }
        };
        let mut conn = Connection::open(folder.store()).unwrap();
        let at_each_step = look.clone();
        conn.progress_handler(
            1,
            Some(move || {
                at_each_step();
                false
            }),
        )
        .unwrap();
        for statement in statements {
            conn.execute_batch(statement).unwrap();
            look();
        }
        let states = states.lock().unwrap();
        assert!(states.len() > 5, "{}", states.len());
        assert!(states.iter().any(|state| state
            .get("store.db-wal")
            .is_some_and(|wal| wal.len() > 4096)));
        for state in states.iter() {
            let copy = Folder::new();
            for (name, content) in state {
                std::fs::write(copy.0.join(name), content).unwrap();
            }
            let sizes: Vec<_> = state
                .iter()
                .map(|(name, content)| (name, content.len()))
                .collect();
            open_sqlite(&descriptor(&copy.store())).unwrap_or_else(|error| {
                panic!("a killed first open left {sizes:?}, and it doesn't open: {error}")
            });
        }
    }
}

/// SQLite adds at most eight bytes to a name for its own files. The folder of a
/// repair needs more, so there can't be one beside this database.
#[cfg(unix)]
#[test]
fn a_database_with_the_longest_name_opens() {
    let folder = Folder::new();
    for len in [240, 247] {
        let path = folder.0.join("n".repeat(len));
        for _ in 0..2 {
            let store = open_sqlite(&descriptor(&path)).unwrap();
            store
                .with_conn(|conn| conn.execute_batch("CREATE TABLE IF NOT EXISTS kept (x)"))
                .unwrap();
        }
        assert!(path.exists());
    }
}
