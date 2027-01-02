use super::{
    super::{initialize_sqlite, ReadPool, SqliteOpenOptions, SqliteStore},
    *,
};
use std::{
    path::PathBuf,
    sync::{atomic::AtomicBool, mpsc},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

const TIMEOUT: Duration = Duration::from_secs(2);
const SCAN: &str = "SELECT sum(length(payload)) FROM pages";

struct TestDir(PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn store(scheduler: &Arc<Scheduler>) -> (TestDir, SqliteStore) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = TestDir(std::env::temp_dir().join(format!(
        "store-idle-cache-{}-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    std::fs::create_dir(&dir.0).unwrap();
    let path = dir.0.join("store.db");
    initialize_sqlite().unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE pages(payload);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 400)
         INSERT INTO pages SELECT randomblob(3000) FROM n;",
    )
    .unwrap();
    let mut store = SqliteStore::for_test(conn, 1);
    store.conn = Writer::new(store.conn.take(), Some(scheduler));
    store.readers = Some(ReadPool::new(
        path.to_string_lossy().into_owned(),
        SqliteOpenOptions::default(),
        Some(scheduler),
    ));
    (dir, store)
}

fn cache_bytes(conn: &Connection) -> i32 {
    let (mut current, mut high) = (0, 0);
    // SAFETY: The live connection is borrowed and both output pointers are valid.
    let rc = unsafe {
        ffi::sqlite3_db_status(
            conn.handle(),
            ffi::SQLITE_DBSTATUS_CACHE_USED,
            &mut current,
            &mut high,
            0,
        )
    };
    assert_eq!(rc, ffi::SQLITE_OK);
    current
}

fn warm(conn: &Connection) {
    assert_eq!(
        conn.query_row(SCAN, [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1_200_000
    );
    assert!(cache_bytes(conn) > 500_000);
}

fn pool(store: &SqliteStore) -> &ReadPool {
    store.readers.as_ref().unwrap()
}

fn reader_cache_bytes(store: &SqliteStore) -> i32 {
    let state = pool(store).cache.state.lock().unwrap();
    state
        .idle
        .iter()
        .map(|reader| cache_bytes(&reader.conn))
        .sum()
}

#[test]
fn returns_writer_and_reader_cache_only_after_idling() {
    let scheduler = Arc::new(Scheduler::new(IDLE_AFTER));
    let (_dir, store) = store(&scheduler);
    let writer_before = store
        .with_conn(|conn| {
            warm(conn);
            Ok(cache_bytes(conn))
        })
        .unwrap();
    store
        .with_read(|conn| {
            warm(conn);
            Ok(())
        })
        .unwrap();
    let reader_before = reader_cache_bytes(&store);

    scheduler.run_ready(scheduler.origin + IDLE_AFTER);
    assert_eq!(reader_cache_bytes(&store), reader_before);
    assert_eq!(
        cache_bytes(store.conn.0.state.lock().unwrap().conn.as_ref().unwrap()),
        writer_before
    );

    scheduler.run_ready(scheduler.origin + 2 * IDLE_AFTER);
    let writer_after = cache_bytes(store.conn.0.state.lock().unwrap().conn.as_ref().unwrap());
    assert!(
        writer_after < writer_before / 4,
        "writer cache: {writer_before} -> {writer_after}"
    );
    let reader_after = reader_cache_bytes(&store);
    assert!(
        reader_after < reader_before / 4,
        "reader cache: {reader_before} -> {reader_after}"
    );
    assert!(scheduler.queue.lock().unwrap().alarms.is_empty());

    store
        .with_read(|conn| {
            warm(conn);
            Ok(())
        })
        .unwrap();
    assert!(reader_cache_bytes(&store) > 500_000);
    scheduler.run_ready(scheduler.origin + 3 * IDLE_AFTER);
    assert!(reader_cache_bytes(&store) < reader_before / 4);
}

#[test]
fn busy_writer_and_reader_are_not_trimmed_or_waited_for() {
    let scheduler = Arc::new(Scheduler::new(IDLE_AFTER));
    let (_dir, store) = store(&scheduler);
    store
        .with_read(|conn| {
            warm(conn);
            Ok(())
        })
        .unwrap();
    let reader = pool(&store).acquire().unwrap();
    let reader_before = cache_bytes(reader.conn.as_ref().unwrap());
    let writer = store.conn.lock();
    warm(&writer);
    let writer_before = cache_bytes(&writer);
    let (done, finished) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(|| {
            scheduler.run_ready(scheduler.origin + 2 * IDLE_AFTER);
            done.send(()).unwrap();
        });
        let attempted = finished.recv_timeout(TIMEOUT);
        let unchanged = (
            cache_bytes(reader.conn.as_ref().unwrap()),
            cache_bytes(&writer),
        );
        drop(writer);
        drop(reader);
        attempted.expect("worker waited for a connection in use");
        assert_eq!(unchanged, (reader_before, writer_before));
    });

    scheduler.run_ready(scheduler.origin + 3 * IDLE_AFTER);
    assert!(reader_cache_bytes(&store) < reader_before / 4);
    assert!(
        cache_bytes(store.conn.0.state.lock().unwrap().conn.as_ref().unwrap()) < writer_before / 4
    );
}

#[test]
fn waiting_writer_has_priority_over_trim() {
    let scheduler = Arc::new(Scheduler::new(IDLE_AFTER));
    let (_dir, store) = store(&scheduler);
    let before = store
        .with_conn(|conn| {
            warm(conn);
            Ok(cache_bytes(conn))
        })
        .unwrap();
    let writer = &store.conn.0;
    // Model a caller parked in Writer::lock while the mutex becomes available.
    writer.waiters.fetch_add(1, Ordering::SeqCst);
    scheduler.run_ready(scheduler.origin + 2 * IDLE_AFTER);
    writer.waiters.fetch_sub(1, Ordering::SeqCst);
    assert_eq!(
        cache_bytes(writer.state.lock().unwrap().conn.as_ref().unwrap()),
        before
    );

    scheduler.run_ready(scheduler.origin + 3 * IDLE_AFTER);
    assert!(cache_bytes(writer.state.lock().unwrap().conn.as_ref().unwrap()) < before / 4);
}

#[test]
fn dropping_store_closes_files_even_if_worker_has_upgraded_its_weak_references() {
    let scheduler = Arc::new(Scheduler::new(IDLE_AFTER));
    let (dir, store) = store(&scheduler);
    store
        .with_read(|conn| {
            warm(conn);
            Ok(())
        })
        .unwrap();
    let wal = dir.0.join("store.db-wal");
    assert!(wal.exists());
    let writer = Arc::clone(&store.conn.0);
    let readers = Arc::clone(&pool(&store).cache);
    // Pause at the point where the worker has its target but has not tried the
    // connection lock. Drop must not depend on these references going away.
    let targets: Vec<_> = scheduler
        .queue
        .lock()
        .unwrap()
        .alarms
        .values()
        .map(|alarm| alarm.target.upgrade().unwrap())
        .collect();
    assert_eq!(targets.len(), 2);
    drop(store);
    assert!(!wal.exists(), "a pending trim held a connection open");
    assert!(writer.state.lock().unwrap().conn.is_none());
    assert!(readers.state.lock().unwrap().idle.is_empty());
    assert!(scheduler.queue.lock().unwrap().alarms.is_empty());
    let now = scheduler.origin + 2 * IDLE_AFTER;
    for target in targets {
        assert_eq!(
            target.try_trim(Tick {
                now,
                idle_after: IDLE_AFTER,
                retry_at: now + IDLE_AFTER
            }),
            None
        );
    }
}

#[test]
fn reader_checkout_reuses_most_recent_connection_even_after_trimming() {
    fn id(reader: &super::super::PooledReader<'_>) -> *mut ffi::sqlite3 {
        // SAFETY: Used only to compare identities while both handles are open.
        unsafe { reader.conn.as_ref().unwrap().handle() }
    }

    let scheduler = Arc::new(Scheduler::new(IDLE_AFTER));
    let (_dir, store) = store(&scheduler);
    let pool = pool(&store);
    let older = pool.acquire().unwrap();
    let newer = pool.acquire().unwrap();
    assert_ne!(id(&older), id(&newer));
    let expected = id(&newer);
    drop(older);
    drop(newer);
    assert_eq!(id(&pool.acquire().unwrap()), expected);

    scheduler.run_ready(scheduler.origin + 2 * IDLE_AFTER);
    assert_eq!(id(&pool.acquire().unwrap()), expected);
}

pub(super) struct WorkerProbe {
    parks: mpsc::Sender<Option<Duration>>,
    wakes: AtomicUsize,
    stop: AtomicBool,
}

impl WorkerProbe {
    pub(super) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub(super) fn waiting(&self, wait: Option<Duration>) {
        let _ = self.parks.send(wait);
    }

    pub(super) fn woke(&self) {
        self.wakes.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn worker_stops_waking_when_every_cache_is_trimmed() {
    let period = Duration::from_millis(20);
    let (parks, parked) = mpsc::channel();
    let scheduler = Arc::new(Scheduler {
        probe: Some(WorkerProbe {
            parks,
            wakes: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
        }),
        ..Scheduler::new(period)
    });
    let (_dir, store) = store(&scheduler);
    store
        .with_read(|conn| {
            warm(conn);
            Ok(())
        })
        .unwrap();
    let worker = Arc::clone(&scheduler);
    let join = thread::spawn(move || worker.run());
    let probe = scheduler.probe.as_ref().unwrap();
    let (quiet, before, after) = loop {
        match parked.recv_timeout(TIMEOUT) {
            Ok(Some(_)) => continue,
            Ok(None) => {
                let before = probe.wakes.load(Ordering::Relaxed);
                let quiet = parked.recv_timeout(5 * period);
                break (quiet, before, probe.wakes.load(Ordering::Relaxed));
            }
            Err(error) => break (Err(error), 0, 0),
        }
    };
    {
        let _queue = scheduler.queue.lock().unwrap();
        probe.stop.store(true, Ordering::Relaxed);
        scheduler.changed.notify_one();
    }
    join.join().unwrap();
    assert_eq!(quiet, Err(mpsc::RecvTimeoutError::Timeout));
    assert_eq!(
        after, before,
        "worker woke while there were no pending trims"
    );
    assert!(
        reader_cache_bytes(&store) < 100_000,
        "reader was never trimmed"
    );
}
