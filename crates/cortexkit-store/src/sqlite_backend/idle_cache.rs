use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Condvar, Mutex, MutexGuard, OnceLock, TryLockError, Weak,
    },
    time::{Duration, Instant},
};

use rusqlite::{ffi, Connection};

#[cfg(test)]
mod tests;

const IDLE_AFTER: Duration = Duration::from_secs(30);

pub(super) trait Trim: Send + Sync {
    // None leaves the target alone until it arms itself again on use.
    fn try_trim(&self, tick: Tick) -> Option<Instant>;
}

#[derive(Clone, Copy)]
pub(super) struct Tick {
    pub(super) now: Instant,
    pub(super) idle_after: Duration,
    pub(super) retry_at: Instant,
}

struct Alarm {
    target: Weak<dyn Trim>,
    // None while the worker is outside the queue lock attempting this alarm.
    due: Option<Instant>,
    generation: u64,
}

#[derive(Default)]
struct Queue {
    alarms: HashMap<usize, Alarm>,
    generation: u64,
}

impl Queue {
    fn earliest(&self) -> Option<Instant> {
        self.alarms.values().filter_map(|alarm| alarm.due).min()
    }
}

pub(super) struct Scheduler {
    period: Duration,
    origin: Instant,
    queue: Mutex<Queue>,
    changed: Condvar,
    #[cfg(test)]
    probe: Option<tests::WorkerProbe>,
}

impl Scheduler {
    pub(super) fn global() -> Option<&'static Arc<Self>> {
        static SCHEDULER: OnceLock<Option<Arc<Scheduler>>> = OnceLock::new();
        SCHEDULER
            .get_or_init(|| {
                let scheduler = Arc::new(Self::new(IDLE_AFTER));
                let worker = Arc::clone(&scheduler);
                std::thread::Builder::new()
                    .name("sqlite-idle-cache".into())
                    .stack_size(128 * 1024)
                    .spawn(move || worker.run())
                    .ok()?;
                Some(scheduler)
            })
            .as_ref()
    }

    fn new(period: Duration) -> Self {
        Self {
            period,
            origin: Instant::now(),
            queue: Mutex::default(),
            changed: Condvar::new(),
            #[cfg(test)]
            probe: None,
        }
    }

    // Round up to a shared clock so staggered stores don't each wake the worker.
    fn bucket(&self, due: Instant) -> Instant {
        let part = due.duration_since(self.origin).as_nanos() % self.period.as_nanos();
        if part == 0 {
            due
        } else {
            // The remainder fits in u64 nanoseconds: the period is 30 seconds.
            due + (self.period - Duration::from_nanos(part as u64))
        }
    }

    pub(super) fn arm<T: Trim + 'static>(&self, target: &Arc<T>, last_used: Instant) {
        let due = self.bucket(last_used + self.period);
        let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        let previous = queue.earliest();
        queue.generation += 1;
        let generation = queue.generation;
        queue.alarms.insert(
            Arc::as_ptr(target) as usize,
            Alarm {
                target: Arc::downgrade(target) as Weak<dyn Trim>,
                due: Some(due),
                generation,
            },
        );
        if previous.is_none_or(|previous| due < previous) {
            self.changed.notify_one();
        }
    }

    pub(super) fn cancel<T: Trim + 'static>(&self, target: &Arc<T>) {
        let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        let previous = queue.earliest();
        queue.alarms.remove(&(Arc::as_ptr(target) as usize));
        if queue.earliest() != previous {
            self.changed.notify_one();
        }
    }

    fn run(&self) {
        let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            #[cfg(test)]
            if self.probe.as_ref().is_some_and(tests::WorkerProbe::stopped) {
                return;
            }
            let now = Instant::now();
            match queue.earliest() {
                Some(due) if due <= now => {
                    drop(queue);
                    self.run_ready(now);
                    queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
                }
                due => queue = self.park(queue, due.map(|due| due - now)),
            }
        }
    }

    fn park<'a>(
        &self,
        queue: MutexGuard<'a, Queue>,
        wait: Option<Duration>,
    ) -> MutexGuard<'a, Queue> {
        #[cfg(test)]
        if let Some(probe) = &self.probe {
            probe.waiting(wait);
        }
        let queue = match wait {
            Some(wait) => {
                self.changed
                    .wait_timeout(queue, wait)
                    .unwrap_or_else(|p| p.into_inner())
                    .0
            }
            None => self.changed.wait(queue).unwrap_or_else(|p| p.into_inner()),
        };
        #[cfg(test)]
        if let Some(probe) = &self.probe {
            probe.woke();
        }
        queue
    }

    fn run_ready(&self, now: Instant) {
        let tick = Tick {
            now,
            idle_after: self.period,
            retry_at: self.bucket(now + Duration::from_nanos(1)),
        };
        loop {
            let (id, generation, target) = {
                let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
                let Some((&id, alarm)) = queue
                    .alarms
                    .iter_mut()
                    .find(|(_, alarm)| alarm.due.is_some_and(|due| due <= now))
                else {
                    return;
                };
                alarm.due = None;
                (id, alarm.generation, alarm.target.clone())
            };
            let next = target.upgrade().and_then(|target| target.try_trim(tick));
            let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(alarm) = queue
                .alarms
                .get_mut(&id)
                .filter(|a| a.generation == generation)
            {
                if let Some(next) = next {
                    alarm.due = Some(self.bucket(next));
                } else {
                    queue.alarms.remove(&id);
                }
            }
        }
    }
}

pub(super) fn try_lock<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

pub(super) fn release(conn: &Connection) {
    // Releasing memory takes SQLite's B-tree locks, which an explicitly
    // shared-cache attachment may share with a busy connection. Main and temp
    // are not shared here; the store creator already checks the main URI.
    // SAFETY: The worker has exclusive access to this live connection. SQLite
    // owns the returned names and filenames, and none outlive this call.
    unsafe {
        let db = conn.handle();
        for index in 2.. {
            let name = ffi::sqlite3_db_name(db, index);
            if name.is_null() {
                break;
            }
            let filename = ffi::sqlite3_db_filename(db, name);
            // SQLite's URI lookup returns the first value, but opening the
            // database processes every occurrence. Be conservative if present.
            if !ffi::sqlite3_uri_parameter(filename, c"cache".as_ptr()).is_null() {
                return;
            }
        }
    }
    let _ = conn.release_memory();
}

struct WriterState {
    conn: Option<Connection>,
    last_used: Instant,
    armed: bool,
}

struct WriterCache {
    state: Mutex<WriterState>,
    waiters: AtomicUsize,
    scheduler: Option<Arc<Scheduler>>,
}

pub(super) struct Writer(Arc<WriterCache>);

impl Writer {
    pub(super) fn new(conn: Connection, scheduler: Option<&Arc<Scheduler>>) -> Self {
        let last_used = Instant::now();
        let writer = Arc::new(WriterCache {
            state: Mutex::new(WriterState {
                conn: Some(conn),
                last_used,
                armed: scheduler.is_some(),
            }),
            waiters: AtomicUsize::new(0),
            scheduler: scheduler.cloned(),
        });
        if let Some(scheduler) = scheduler {
            scheduler.arm(&writer, last_used);
        }
        Self(writer)
    }

    pub(super) fn lock(&self) -> WriterGuard<'_> {
        let state = try_lock(&self.0.state).unwrap_or_else(|| {
            self.0.waiters.fetch_add(1, Ordering::SeqCst);
            let guard = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
            self.0.waiters.fetch_sub(1, Ordering::SeqCst);
            guard
        });
        WriterGuard {
            writer: &self.0,
            state,
        }
    }

    pub(super) fn take(&mut self) -> Connection {
        // Even a worker that upgraded its weak pointer must find an empty slot
        // after close. The lock only waits for a release already in progress.
        let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(scheduler) = self.0.scheduler.as_ref().filter(|_| state.armed) {
            scheduler.cancel(&self.0);
        }
        state.conn.take().expect("open writer")
    }
}

pub(super) struct WriterGuard<'a> {
    writer: &'a Arc<WriterCache>,
    state: MutexGuard<'a, WriterState>,
}

impl Deref for WriterGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.state.conn.as_ref().expect("open writer")
    }
}

impl DerefMut for WriterGuard<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.state.conn.as_mut().expect("open writer")
    }
}

impl Drop for WriterGuard<'_> {
    fn drop(&mut self) {
        if let Some(scheduler) = &self.writer.scheduler {
            let now = Instant::now();
            self.state.last_used = now;
            // An armed timer can pick up the newer timestamp on its next wake.
            if !self.state.armed {
                self.state.armed = true;
                scheduler.arm(self.writer, now);
            }
        }
    }
}

impl Trim for WriterCache {
    fn try_trim(&self, tick: Tick) -> Option<Instant> {
        let Some(mut state) = try_lock(&self.state) else {
            return Some(tick.retry_at);
        };
        let conn = state.conn.as_ref()?;
        if self.waiters.load(Ordering::SeqCst) != 0 {
            return Some(tick.retry_at);
        }
        let due = state.last_used + tick.idle_after;
        if due > tick.now {
            return Some(due);
        }
        // A caller can leave a transaction open for its next call. The writer
        // is not idle in that case, even if nobody is holding the mutex now.
        if conn.is_autocommit() {
            release(conn);
        }
        state.armed = false;
        None
    }
}
