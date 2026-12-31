//! `store::Store` against a real second process that uses the store.

#![cfg(any(target_os = "linux", target_vendor = "apple", windows))]

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::SystemTime,
};

use cortexkit_doctor::store::{NotRead, Store, READ_PRAGMAS};
use cortexkit_store::{open_sqlite, Isolation, SqliteStore, StorageBackend, StorageDescriptor};
use rusqlite::{config::DbConfig, Connection, OpenFlags};

const ROLE: &str = "CORTEXKIT_DOCTOR_TEST_ROLE";
const STORE: &str = "CORTEXKIT_DOCTOR_TEST_STORE";

/// Starts of the module in the test that checks and starts at the same time.
const STARTS: usize = 300;

fn open_as_module(database: &Path) -> SqliteStore {
    open_sqlite(&StorageDescriptor {
        module_id: "store-check-tests".into(),
        storage_namespace: "main".into(),
        isolation: Isolation::Module,
        backend: StorageBackend::Sqlite {
            path: database.to_str().unwrap().into(),
        },
    })
    .expect("the module gets its lease and opens its store")
}

fn write(store: &SqliteStore, value: i64) {
    store
        .with_conn(|conn| {
            conn.execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS points (value INTEGER);
                 INSERT INTO points VALUES ({value});"
            ))
        })
        .expect("the module writes its store");
}

/// Tells the parent process that the role is reached, then waits until the
/// parent closes stdin.
fn ready_and_wait() {
    println!("\nready");
    std::io::stdout().flush().unwrap();
    std::io::stdin().read_line(&mut String::new()).unwrap();
}

/// Not a test of its own: other tests start this binary again to run it as the
/// second process, in the role that the environment names.
#[test]
fn second_process() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let database = PathBuf::from(std::env::var_os(STORE).unwrap());
    match role.as_str() {
        // The module: takes its lease, commits to the `-wal` file, closes.
        "module" => {
            let store = open_as_module(&database);
            write(&store, 2);
            ready_and_wait();
            drop(store);
        }
        // The module, ending normally without closing its connection.
        "module-exits" => {
            let store = open_as_module(&database);
            write(&store, 2);
            ready_and_wait();
            std::process::exit(0);
        }
        // The first moment of a module's start: the lease is locked, and nothing
        // is written to it yet.
        "lock-only" => {
            let lease = lease_file(&database);
            let file = File::options().read(true).write(true).open(lease).unwrap();
            fs2::FileExt::try_lock_exclusive(&file).unwrap();
            ready_and_wait();
        }
        // A person with `sqlite3`, or a backup: no lease.
        "sqlite" => {
            let conn = Connection::open(&database).unwrap();
            let _: i64 = conn
                .query_row("SELECT max(value) FROM points", [], |row| row.get(0))
                .unwrap();
            ready_and_wait();
        }
        // In the middle of a write to a rollback-journal store, with part of it
        // already in the database file.
        "half-written" => {
            let len = || fs::metadata(&database).unwrap().len();
            let before = len();
            let conn = Connection::open(&database).unwrap();
            conn.execute_batch(
                "PRAGMA cache_size=1; BEGIN; UPDATE points SET value = value + 1000;",
            )
            .unwrap();
            // SQLite keeps changed pages in memory while another program holds a read
            // lock on the file, and tries again with the next page.
            for _ in 0..100 {
                conn.execute_batch(
                    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
                     INSERT INTO points SELECT 5000 FROM n;",
                )
                .unwrap();
                if len() > before {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            ready_and_wait();
        }
        "starts-often" => {
            for value in 1..=2 {
                write(&open_as_module(&database), value);
            }
            // Leaves the `-wal` and `-shm` files, as a killed module does.
            let store = open_as_module(&database);
            write(&store, 3);
            std::process::exit(0);
        }
        _ => panic!("unknown role {role}"),
    }
}

/// The second process. Dropping it kills only that child.
struct Second(Child);

impl Second {
    fn spawn(role: &str, database: &Path) -> Self {
        Self(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "second_process", "--nocapture"])
                .env(ROLE, role)
                .env(STORE, database)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }

    fn start(role: &str, database: &Path) -> Self {
        let mut second = Self::spawn(role, database);
        let ready = BufReader::new(second.0.stdout.as_mut().unwrap())
            .lines()
            .any(|line| line.unwrap() == "ready");
        assert!(ready, "the second process ended before it was ready");
        second
    }

    fn stop(mut self) {
        drop(self.0.stdin.take());
        assert!(self.0.wait().unwrap().success());
    }

    fn kill(mut self) {
        // `wait` closes the input first, and the second process ends properly when
        // that closes. A killed process can still get as far on another thread.
        let input = self.0.stdin.take();
        self.0.kill().unwrap();
        self.0.wait().unwrap();
        drop(input);
    }
}

impl Drop for Second {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn lease_file(database: &Path) -> PathBuf {
    fs::read_dir(database.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|name| name == "lease"))
        .expect("a lease file beside the store")
}

struct Fixture {
    dir: tempfile::TempDir,
    database: PathBuf,
}

impl Fixture {
    /// A folder whose name needs escaping in a URI, with no store in it.
    fn empty() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("a module's 100% störe #1");
        fs::create_dir(&folder).unwrap();
        let database = folder.join("store.db");
        Self { dir, database }
    }

    /// A store that a module wrote the value 1 to and closed.
    fn new() -> Self {
        let fixture = Self::empty();
        write(&open_as_module(&fixture.database), 1);
        assert_eq!(fixture.len("-wal"), 0, "the module closed its store");
        fixture
    }

    /// A store whose value 2 is in the `-wal` file only.
    fn with_log() -> Self {
        let fixture = Self::new();
        Second::start("module-exits", &fixture.database).stop();
        assert!(fixture.len("-wal") > 0);
        assert!(fixture.beside("-shm").exists());
        fixture
    }

    /// A rollback-journal store with the value 1 and no lease.
    fn with_rollback_journal(mode: &str) -> Self {
        let fixture = Self::empty();
        let conn = Connection::open(&fixture.database).unwrap();
        conn.pragma_update(None, "journal_mode", mode).unwrap();
        conn.execute_batch(
            "CREATE TABLE points (value INTEGER); INSERT INTO points VALUES (0);
             UPDATE points SET value = 1;",
        )
        .unwrap();
        drop(conn);
        fixture
    }

    fn beside(&self, suffix: &str) -> PathBuf {
        beside(&self.database, suffix)
    }

    fn len(&self, suffix: &str) -> u64 {
        fs::metadata(self.beside(suffix)).map_or(0, |metadata| metadata.len())
    }

    fn read(&self) -> Result<Option<i64>, NotRead> {
        Store::new(&self.database)
            .read(newest)
            .map(|read| read.map(Result::unwrap))
    }

    /// The outcome of a check that must not change anything.
    fn read_unchanged(&self) -> Result<Option<i64>, NotRead> {
        let before = snapshot(self.database.parent().unwrap());
        let read = self.read();
        assert_eq!(snapshot(self.database.parent().unwrap()), before);
        read
    }
}

fn beside(database: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", database.to_str().unwrap()))
}

/// What a module's check does with the URI it is given.
fn newest(uri: &str) -> rusqlite::Result<i64> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let conn = Connection::open_with_flags(uri, flags)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    conn.execute_batch(READ_PRAGMAS)?;
    let check: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(rusqlite::Error::InvalidQuery);
    }
    conn.query_row("SELECT max(value) FROM points", [], |row| row.get(0))
}

/// Every file of a folder with its contents and times, and the folder's own
/// time, which moves when a file is created or removed. Contents are `None` only
/// where Windows refuses to read bytes that a running holder has locked.
fn snapshot(folder: &Path) -> BTreeMap<PathBuf, (Vec<SystemTime>, Option<Vec<u8>>)> {
    let mut paths: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.push(folder.into());
    paths
        .into_iter()
        .map(|path| {
            let metadata = fs::metadata(&path).unwrap();
            let mut times = vec![metadata.modified().unwrap()];
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let changed =
                    std::time::Duration::new(metadata.ctime() as u64, metadata.ctime_nsec() as u32);
                times.push(SystemTime::UNIX_EPOCH + changed);
            }
            times.extend(metadata.created());
            let contents = match fs::read(&path) {
                _ if metadata.is_dir() => Some(Vec::new()),
                Ok(contents) => Some(contents),
                Err(error) if cfg!(windows) && error.raw_os_error() == Some(33) => None,
                Err(error) => panic!("{}: {error}", path.display()),
            };
            (path, (times, contents))
        })
        .collect()
}

fn in_use<T: std::fmt::Debug>(read: Result<T, NotRead>) {
    assert!(matches!(read, Err(NotRead::InUse)), "{read:?}");
}

#[test]
fn a_running_modules_store_is_in_use_and_is_not_opened() {
    let fixture = Fixture::new();
    let module = Second::start("module", &fixture.database);
    let before = snapshot(fixture.database.parent().unwrap());
    in_use(Store::new(&fixture.database).read(|_| panic!("opened a store in use")));
    assert_eq!(snapshot(fixture.database.parent().unwrap()), before);
    module.stop();
}

#[test]
fn a_store_closed_by_its_module_is_read_without_change() {
    let fixture = Fixture::new();
    Second::start("module", &fixture.database).stop();
    assert_eq!(fixture.len("-wal"), 0);
    assert_eq!(fixture.read_unchanged().unwrap(), Some(2));
}

/// The module ended normally, and its `-wal` and `-shm` files are still there.
#[test]
fn files_left_by_an_ended_module_are_read_without_change() {
    let fixture = Fixture::with_log();
    assert_eq!(fixture.read_unchanged().unwrap(), Some(2));
}

#[test]
fn a_killed_modules_store_is_read_without_change_and_opens_again() {
    let fixture = Fixture::new();
    Second::start("module", &fixture.database).kill();
    assert!(fixture.len("-wal") > 0);
    assert_eq!(fixture.read_unchanged().unwrap(), Some(2));
    write(&open_as_module(&fixture.database), 3);
    assert_eq!(fixture.read_unchanged().unwrap(), Some(3));
}

#[test]
fn a_module_that_starts_during_the_check_makes_the_result_not_count() {
    for fixture in [Fixture::new(), Fixture::with_log()] {
        let mut module = None;
        in_use(Store::new(&fixture.database).read(|uri| {
            let read = newest(uri);
            module = Some(Second::start("module", &fixture.database));
            read
        }));
        module.unwrap().stop();
    }
}

/// Nothing is written yet, so only asking about the lease again shows it. An
/// error of the read doesn't count either.
#[test]
fn a_lease_taken_during_the_check_is_seen_before_anything_is_written() {
    let fixture = Fixture::new();
    let mut module = None;
    in_use(Store::new(&fixture.database).read(|_| {
        module = Some(Second::start("lock-only", &fixture.database));
        Err::<(), _>("unreadable")
    }));
    module.unwrap().stop();
}

/// Nobody holds the store when the check asks again, but its files changed.
#[test]
fn a_module_that_starts_and_ends_during_the_check_makes_the_result_not_count() {
    let fixture = Fixture::new();
    in_use(Store::new(&fixture.database).read(|uri| {
        let read = newest(uri);
        Second::start("module", &fixture.database).stop();
        read
    }));
    assert_eq!(fixture.read_unchanged().unwrap(), Some(2));
}

#[test]
fn a_store_open_in_sqlite_without_the_lease_is_in_use() {
    let fixture = Fixture::with_log();
    let sqlite = Second::start("sqlite", &fixture.database);
    in_use(fixture.read_unchanged());
    sqlite.stop();
}

/// SQLite would have to create the `-shm` file.
#[test]
fn a_log_without_shared_memory_is_not_read_and_nothing_is_created() {
    let fixture = Fixture::with_log();
    fs::remove_file(fixture.beside("-shm")).unwrap();
    let read = fixture.read_unchanged();
    assert!(matches!(read, Err(NotRead::LogNeedsWrite)), "{read:?}");
}

/// SQLite would look for a valid start for many seconds and then report an error.
#[test]
fn a_log_whose_start_is_damaged_is_left_to_the_module() {
    // The magic number, and a page size that is too small, no power of two, too large.
    for (at, bytes) in [
        (0, [0, 0, 0, 0]),
        (8, 256_u32.to_be_bytes()),
        (8, 4097_u32.to_be_bytes()),
        (8, 131_072_u32.to_be_bytes()),
    ] {
        let fixture = Fixture::with_log();
        let mut log = fs::read(fixture.beside("-wal")).unwrap();
        log[at..at + 4].copy_from_slice(&bytes);
        fs::write(fixture.beside("-wal"), log).unwrap();
        let read = fixture.read_unchanged();
        assert!(
            matches!(read, Err(NotRead::LogNeedsWrite)),
            "{at}: {read:?}"
        );
        // The module itself ignores such a log and works.
        write(&open_as_module(&fixture.database), 3);
        assert_eq!(fixture.read().unwrap(), Some(3));
    }
}

/// SQLite ignores these by itself and reads the database without them.
#[test]
fn a_log_without_any_start_does_not_keep_the_store_from_being_read() {
    let zeros = |log: &mut Vec<u8>| log[..32].fill(0);
    let short = |log: &mut Vec<u8>| log.truncate(31);
    for damage in [&zeros as &dyn Fn(&mut Vec<u8>), &short] {
        let fixture = Fixture::with_log();
        let mut log = fs::read(fixture.beside("-wal")).unwrap();
        damage(&mut log);
        fs::write(fixture.beside("-wal"), log).unwrap();
        assert_eq!(fixture.read_unchanged().unwrap(), Some(1));
    }
}

/// A module that ends right after it began a new log leaves only the header. SQLite takes
/// such a log for empty, but would look at its header again and again for many seconds.
#[test]
fn a_log_with_only_its_header_does_not_keep_the_store_from_being_read() {
    let damaged = |log: &mut Vec<u8>| log[0] = 0;
    let good = |_: &mut Vec<u8>| {};
    for change in [&good as &dyn Fn(&mut Vec<u8>), &damaged] {
        for shared_memory in [true, false] {
            let fixture = Fixture::with_log();
            let mut log = fs::read(fixture.beside("-wal")).unwrap();
            log.truncate(32);
            change(&mut log);
            fs::write(fixture.beside("-wal"), log).unwrap();
            if !shared_memory {
                fs::remove_file(fixture.beside("-shm")).unwrap();
            }
            let started = std::time::Instant::now();
            assert_eq!(fixture.read_unchanged().unwrap(), Some(1));
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
        }
    }
}

/// With one byte more it could hold a change, so nothing may leave it out.
#[test]
fn a_log_that_is_longer_than_its_header_is_never_left_out() {
    let fixture = Fixture::with_log();
    let mut log = fs::read(fixture.beside("-wal")).unwrap();
    log.truncate(33);
    fs::write(fixture.beside("-wal"), log).unwrap();
    fs::remove_file(fixture.beside("-shm")).unwrap();
    let read = fixture.read_unchanged();
    assert!(matches!(read, Err(NotRead::LogNeedsWrite)), "{read:?}");
}

/// Whoever wrote the header may still be running and keep the lease elsewhere.
#[test]
fn a_log_with_only_its_header_and_no_lease_file_may_be_in_use() {
    let fixture = Fixture::with_log();
    let mut log = fs::read(fixture.beside("-wal")).unwrap();
    log.truncate(32);
    fs::write(fixture.beside("-wal"), log).unwrap();
    let lease = lease_file(&fixture.database);
    let elsewhere = fixture.dir.path().join(lease.file_name().unwrap());
    fs::rename(lease, elsewhere).unwrap();
    let read = fixture.read_unchanged();
    assert!(matches!(read, Err(NotRead::LogWithoutLease)), "{read:?}");
}

/// SQLite deletes the `-wal` file of an empty database.
#[test]
fn the_log_of_an_empty_database_is_kept() {
    let fixture = Fixture::with_log();
    File::create(&fixture.database).unwrap();
    let read = fixture.read_unchanged();
    assert!(matches!(read, Err(NotRead::LogNeedsWrite)), "{read:?}");
}

#[test]
fn a_log_without_any_lease_file_may_be_in_use() {
    let fixture = Fixture::with_log();
    let lease = lease_file(&fixture.database);
    let elsewhere = fixture.dir.path().join(lease.file_name().unwrap());
    fs::rename(lease, elsewhere).unwrap();
    let read = fixture.read_unchanged();
    assert!(matches!(read, Err(NotRead::LogWithoutLease)), "{read:?}");
    let read = Store::new(&fixture.database)
        .with_lease_dir(fixture.dir.path())
        .read(newest);
    assert_eq!(read.unwrap().unwrap().unwrap(), 2);
}

#[test]
fn an_interrupted_write_is_reported_and_not_undone() {
    let fixture = Fixture::with_rollback_journal("DELETE");
    let original = fs::read(&fixture.database).unwrap();
    Second::start("half-written", &fixture.database).kill();
    assert_ne!(fs::read(&fixture.database).unwrap(), original);
    let read = fixture.read_unchanged();
    assert!(matches!(read, Err(NotRead::InterruptedWrite)), "{read:?}");
}

/// `journal_mode=PERSIST` keeps the file of a completed write.
#[test]
fn a_finished_journal_does_not_keep_the_store_from_being_read() {
    let fixture = Fixture::with_rollback_journal("PERSIST");
    assert!(fixture.len("-journal") > 0);
    assert_eq!(fixture.read_unchanged().unwrap(), Some(1));
}

#[test]
fn a_missing_store_is_no_store() {
    let fixture = Fixture::empty();
    assert_eq!(fixture.read_unchanged().unwrap(), None);
}

#[cfg(unix)]
#[test]
fn a_linked_store_is_read_only_inside_its_folder() {
    let fixture = Fixture::with_log();
    let folder = fixture.database.parent().unwrap();
    let link = folder.join("link.db");
    std::os::unix::fs::symlink(&fixture.database, &link).unwrap();
    let read = |link: &Path| Store::new(link).read(newest).map(|read| read.unwrap());
    assert_eq!(read(&link).unwrap().unwrap(), 2);

    fs::write(beside(&link, "-wal"), "a log").unwrap();
    in_use(read(&link));

    let outside = fixture.dir.path().join("link.db");
    std::os::unix::fs::symlink(&fixture.database, &outside).unwrap();
    assert_eq!(
        read(&outside).unwrap().unwrap(),
        2,
        "a folder below the link"
    );

    let other = tempfile::tempdir().unwrap();
    let elsewhere = other.path().join("link.db");
    std::os::unix::fs::symlink(&fixture.database, &elsewhere).unwrap();
    let read = read(&elsewhere);
    assert!(matches!(read, Err(NotRead::LinkElsewhere)), "{read:?}");
}

/// Reaches this computer's own disk over the network, which Windows allows an
/// administrator.
#[cfg(windows)]
#[test]
fn a_store_on_a_network_share_may_be_in_use() {
    let fixture = Fixture::new();
    let local = std::path::absolute(&fixture.database).unwrap();
    let (drive, rest) = local.to_str().unwrap().split_once(':').unwrap();
    let shared = PathBuf::from(format!(r"\\localhost\{drive}$\{}", &rest[1..]));
    if let Err(error) = fs::metadata(&shared) {
        eprintln!("skipped: {} can't be reached: {error}", shared.display());
        return;
    }
    let read = Store::new(&shared).read(newest);
    assert!(matches!(read, Err(NotRead::NetworkFileSystem)), "{read:?}");
}

/// Checks that run all the time never refuse a starting module its lease, its
/// open or its write.
#[test]
fn a_module_that_starts_during_checks_always_gets_its_store() {
    let fixture = Fixture::new();
    let mut checked = 0;
    let mut starts = 0;
    // On a slow computer the module can have its store in use at every look, so
    // go on until one check has read it while the module ran.
    while starts < STARTS || (checked == 0 && starts < 20 * STARTS) {
        // The role ends after three starts and leaves a log behind, so checks
        // meet the store in every state.
        let mut module = Second::spawn("starts-often", &fixture.database);
        starts += 3;
        while module.0.try_wait().unwrap().is_none() {
            checked += usize::from(checked_now(&fixture));
        }
        module.stop();
        assert!(checked_now(&fixture), "nobody has the store in use now");
    }
    assert!(checked > 0, "no check ran beside a starting module");
}

/// Whether a check read the store. While a module starts and stops, SQLite may
/// report an error, but only a check whose result doesn't count may meet one.
fn checked_now(fixture: &Fixture) -> bool {
    match Store::new(&fixture.database).read(newest) {
        Ok(read) => {
            read.unwrap().expect("a counted read has no error");
            true
        }
        Err(NotRead::InUse) => false,
        Err(NotRead::LogNeedsWrite) => false,
        Err(error) => panic!("{error}"),
    }
}
