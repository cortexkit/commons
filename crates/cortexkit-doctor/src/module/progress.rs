use std::collections::VecDeque;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::progress::FixProgress;

const INTERVAL: Duration = Duration::from_millis(200);
const FINISH_GRACE: Duration = Duration::from_millis(20);
const CAPACITY: usize = 16;

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

#[derive(Default)]
struct Active {
    writer: Option<Writer>,
}

pub(super) struct Scope(bool);

impl Scope {
    pub(super) fn enter(enabled: bool) -> Self {
        if enabled {
            *ACTIVE.lock().unwrap() = Some(Active::default());
        }
        Self(enabled)
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.0 {
            let active = ACTIVE.lock().unwrap().take();
            drop(active);
        }
    }
}

/// Send a best-effort progress update from a fix callback or one of its threads.
///
/// Does nothing unless the caller announced `fix-progress/v1`. Invalid text or
/// counts are ignored. Count-only updates within one sentence are coalesced;
/// a new sentence does not wait for the count interval. Nothing waits on stderr.
pub fn progress(sentence: &str, counts: Option<(u64, u64)>) {
    let Ok(mut active) = ACTIVE.try_lock() else {
        return;
    };
    let Some(active) = active.as_mut() else {
        return;
    };
    let Some(update) = FixProgress::new(sentence, counts) else {
        return;
    };
    let writer = active.writer.get_or_insert_with(Writer::start);
    writer.push(update);
}

#[derive(Default)]
struct Pending {
    queue: VecDeque<FixProgress>,
    closed: bool,
}

type Shared = (Mutex<Pending>, Condvar);

struct Writer {
    pending: Arc<Shared>,
    finished: mpsc::Receiver<()>,
}

impl Writer {
    fn start() -> Self {
        let pending = Arc::<Shared>::default();
        let (finished, receiver) = mpsc::channel();
        let work = pending.clone();
        // A pipe write can block on any platform. Only this worker writes to
        // it, without taking Rust's stderr lock away from the repair.
        let _ = thread::Builder::new().spawn(move || {
            if prepare_stderr() {
                write_updates(&work, |step| {
                    if let Ok(mut line) = serde_json::to_vec(step) {
                        line.push(b'\n');
                        write_stderr(&line);
                    }
                });
            }
            let _ = finished.send(());
        });
        Self {
            pending,
            finished: receiver,
        }
    }

    fn push(&self, update: FixProgress) {
        let (pending, wake) = &*self.pending;
        let mut pending = pending.lock().unwrap();
        let queue = &mut pending.queue;
        if queue
            .back()
            .is_some_and(|last| last.sentence() == update.sentence())
        {
            queue.pop_back();
        } else if queue.len() == CAPACITY {
            queue.pop_front();
        }
        queue.push_back(update);
        wake.notify_one();
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let (pending, wake) = &*self.pending;
        pending.lock().unwrap().closed = true;
        wake.notify_one();
        // Give a fast repair's last new sentence a chance to leave the pipe,
        // but do not join a worker that may be stuck in a write.
        let _ = self.finished.recv_timeout(FINISH_GRACE);
    }
}

fn write_updates((shared, wake): &Shared, mut write: impl FnMut(&FixProgress)) {
    let mut last: Option<(FixProgress, Instant)> = None;
    let mut pending = shared.lock().unwrap();
    loop {
        if let Some(update) = pending.queue.front() {
            let delay = last.as_ref().and_then(|(previous, sent)| {
                (previous.sentence() == update.sentence())
                    .then(|| INTERVAL.saturating_sub(sent.elapsed()))
            });
            if let Some(delay) = delay.filter(|delay| !delay.is_zero()) {
                if pending.queue.len() > 1 || pending.closed {
                    // An old count is no longer useful once the sentence changes.
                    pending.queue.pop_front();
                } else {
                    (pending, _) = wake.wait_timeout(pending, delay).unwrap();
                }
                continue;
            }
            let update = pending.queue.pop_front().unwrap();
            drop(pending);
            if last
                .as_ref()
                .is_none_or(|(previous, _)| *previous != update)
            {
                write(&update);
                last = Some((update, Instant::now()));
            }
            pending = shared.lock().unwrap();
        } else if pending.closed {
            break;
        } else {
            pending = wake.wait(pending).unwrap();
        }
    }
}

#[cfg(unix)]
fn prepare_stderr() -> bool {
    // SAFETY: the set has writable storage. Block SIGPIPE only in this
    // dedicated thread so a closed reader cannot end the whole repair, even
    // in a binary that kept the system's default signal disposition.
    unsafe {
        let mut blocked = std::mem::zeroed();
        libc::sigemptyset(&mut blocked);
        libc::sigaddset(&mut blocked, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, std::ptr::null_mut()) == 0
    }
}

#[cfg(unix)]
fn write_stderr(line: &[u8]) {
    // SAFETY: the slice stays live for the write. A closed descriptor, an
    // interrupted write or a short write is a lost update, not a repair error.
    unsafe { libc::write(libc::STDERR_FILENO, line.as_ptr().cast(), line.len()) };
}

#[cfg(windows)]
fn prepare_stderr() -> bool {
    true
}

#[cfg(windows)]
fn write_stderr(line: &[u8]) {
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};

    let mut written = 0;
    // SAFETY: the byte buffer and count live for the synchronous write. A
    // missing or closed stderr handle returns an error that can be ignored.
    unsafe {
        WriteFile(
            GetStdHandle(STD_ERROR_HANDLE),
            line.as_ptr(),
            line.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fix_progress_coalesces_counts_without_delaying_a_changed_sentence() {
        let pending = Arc::<Shared>::default();
        let (finished, receiver) = mpsc::channel();
        let (send, received) = mpsc::channel();
        let work = pending.clone();
        let (resume, await_resume) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut first = true;
            write_updates(&work, |step| {
                send.send((step.clone(), Instant::now())).unwrap();
                if first {
                    first = false;
                    await_resume.recv().unwrap();
                }
            });
            finished.send(()).unwrap();
        });
        let writer = Writer {
            pending,
            finished: receiver,
        };
        let step = |sentence, done| FixProgress::new(sentence, Some((done, 5))).unwrap();
        writer.push(step("Reading…", 0));
        let (first, _) = received.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(first.counts(), Some((0, 5)));
        writer.push(step("Reading…", 1));
        writer.push(step("Reading…", 2));
        let resumed = Instant::now();
        resume.send(()).unwrap();
        let (newest, sent) = received.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(newest.counts(), Some((2, 5)));
        assert!(sent.duration_since(resumed) >= INTERVAL);
        writer.push(step("Reading…", 3));
        writer.push(step("Writing…", 4));
        // Closing with a pending count must not suppress the new sentence.
        drop(writer);
        let (changed, _) = received.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(changed.sentence(), "Writing…");
        assert_eq!(changed.counts(), Some((4, 5)));
        worker.join().unwrap();
    }
}
