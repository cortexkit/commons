use std::collections::VecDeque;
use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use crate::progress::{FixProgress, Lines};

pub(super) type Update<'a> = dyn FnMut(FixProgress) + 'a;

pub(super) struct DecodeSteps<'a> {
    lines: Lines,
    update: Option<&'a mut Update<'a>>,
}

impl<'a> DecodeSteps<'a> {
    pub(super) fn new(update: Option<&'a mut Update<'a>>) -> Self {
        Self {
            lines: Lines::default(),
            update,
        }
    }

    pub(super) fn take(&mut self, bytes: &[u8]) {
        if let Some(update) = self.update.as_deref_mut() {
            self.lines.take(bytes, update);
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
    use std::time::Duration;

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
