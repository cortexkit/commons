use std::collections::VecDeque;
use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::progress::{FixProgress, Lines};

use super::ReadOptions;

pub(super) type Update<'a> = dyn FnMut(FixProgress) + 'a;

pub(super) struct DecodeSteps<'a> {
    lines: Lines,
    update: Option<&'a mut Update<'a>>,
    deadline: Deadline,
}

impl<'a> DecodeSteps<'a> {
    pub(super) fn new(start: Instant, timeout: Duration, options: ReadOptions<'a>) -> Self {
        Self {
            lines: Lines::default(),
            update: options.update,
            deadline: Deadline {
                start,
                timeout,
                total: options.progress_total,
                last_progress: start,
                latest: None,
            },
        }
    }

    pub(super) fn remaining(&self) -> Duration {
        self.deadline.remaining(Instant::now())
    }

    pub(super) fn take(&mut self, bytes: &[u8]) {
        if let Some(update) = self.update.as_deref_mut() {
            let arrived = Instant::now();
            self.lines.take(bytes, |step| {
                // Queue overflow or a blocked callback must not hide progress.
                self.deadline.observe(&step, arrived);
                update(step);
            });
        }
    }

    pub(super) fn drain(&mut self, pipe: &mut impl Read, mut queued: usize, buffer: &mut [u8]) {
        while queued != 0 {
            let cap = queued.min(buffer.len());
            match pipe.read(&mut buffer[..cap]) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    queued -= n;
                    self.take(&buffer[..n]);
                }
            }
        }
    }
}

struct Deadline {
    start: Instant,
    timeout: Duration,
    total: Option<Duration>,
    last_progress: Instant,
    latest: Option<FixProgress>,
}

impl Deadline {
    fn remaining(&self, now: Instant) -> Duration {
        let idle = self.timeout.saturating_sub(now - self.last_progress);
        self.total.map_or(idle, |total| {
            idle.min(total.saturating_sub(now - self.start))
        })
    }

    fn observe(&mut self, step: &FixProgress, arrived: Instant) {
        if self.total.is_none() || self.remaining(arrived).is_zero() {
            return;
        }
        if self.latest.as_ref().is_none_or(|previous| {
            step.sentence() != previous.sentence()
                || step
                    .counts()
                    .zip(previous.counts())
                    .is_some_and(|((done, _), (before, _))| done > before)
        }) {
            self.last_progress = arrived;
        }
        self.latest = Some(step.clone());
    }
}

const CAPACITY: usize = 8;

#[derive(Default)]
struct Pending {
    steps: VecDeque<FixProgress>,
    closed: bool,
}

type Shared = (Mutex<Pending>, Condvar);

pub(super) struct Delivery(Arc<Shared>);

impl Delivery {
    pub(super) fn new(mut callback: impl FnMut(FixProgress) + Send + 'static) -> Self {
        let shared = Arc::<Shared>::default();
        let worker = shared.clone();
        if thread::Builder::new()
            .spawn(move || {
                let (pending, wake) = &*worker;
                loop {
                    let mut queue = wake
                        .wait_while(pending.lock().unwrap(), |queue| {
                            !queue.closed && queue.steps.is_empty()
                        })
                        .unwrap();
                    if queue.closed {
                        break;
                    }
                    // Claim the in-flight call before releasing the lock; closing
                    // the queue prevents all further claims, not this one call.
                    let step = queue.steps.pop_front().unwrap();
                    drop(queue);
                    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| callback(step))) {
                        close(&worker);
                        // Dropping a custom panic payload may itself panic.
                        std::mem::forget(payload);
                        break;
                    }
                }
            })
            .is_err()
        {
            close(&shared);
        }
        Self(shared)
    }

    pub(super) fn push(&self, step: FixProgress) {
        let (pending, wake) = &*self.0;
        let mut pending = pending.lock().unwrap();
        if !pending.closed {
            if pending.steps.len() == CAPACITY {
                pending.steps.pop_front();
            }
            pending.steps.push_back(step);
            wake.notify_one();
        }
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        close(&self.0);
    }
}

fn close((pending, wake): &Shared) {
    let mut pending = pending.lock().unwrap();
    pending.closed = true;
    pending.steps.clear();
    wake.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn fix_progress_deadline_compares_with_the_newest_valid_step() {
        let start = Instant::now();
        let mut deadline = Deadline {
            start,
            timeout: Duration::from_secs(10),
            total: Some(Duration::from_secs(30)),
            last_progress: start,
            latest: None,
        };
        for (elapsed, sentence, counts, renewed_at) in [
            (1, "Copying rows.", Some((4, 10)), 1),
            (2, "Copying rows.", Some((4, 20)), 1),
            (3, "Copying rows.", Some((2, 20)), 1),
            (4, "Copying rows.", Some((3, 20)), 4),
            (5, "Checking rows.", None, 5),
            (6, "Checking rows.", None, 5),
            (16, "Storing rows.", None, 5),
        ] {
            let step = FixProgress::new(sentence, counts).unwrap();
            deadline.observe(&step, start + Duration::from_secs(elapsed));
            assert_eq!(
                deadline.last_progress,
                start + Duration::from_secs(renewed_at)
            );
        }
    }

    #[test]
    fn fix_progress_queue_drops_the_oldest_when_delivery_is_slow() {
        let (send, received) = mpsc::channel();
        let (resume, blocked) = mpsc::channel();
        let delivery = Delivery::new(move |step| {
            let (done, _) = step.counts().unwrap();
            send.send(done).unwrap();
            if done == 0 {
                blocked.recv().unwrap();
            }
        });
        let step = |done| FixProgress::new("Reading…", Some((done, 20))).unwrap();
        delivery.push(step(0));
        assert_eq!(received.recv_timeout(Duration::from_secs(2)), Ok(0));
        for done in 1..=20 {
            delivery.push(step(done));
        }
        resume.send(()).unwrap();
        for expected in 13..=20 {
            assert_eq!(received.recv_timeout(Duration::from_secs(2)), Ok(expected));
        }
    }

    #[test]
    fn fix_progress_callback_panic_stops_delivering_without_unwinding_the_runner() {
        let (send, received) = mpsc::channel();
        let delivery = Delivery::new(move |step| {
            send.send(step).unwrap();
            panic!("a progress callback panicked");
        });
        for sentence in ["Reading…", "Writing…"] {
            delivery.push(FixProgress::new(sentence, None).unwrap());
        }
        assert_eq!(
            received
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .sentence(),
            "Reading…"
        );
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
