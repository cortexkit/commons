use super::delete::Deletes;
use super::filter::Remove;
use super::kernel::{Call, Listener};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// Delete workers never consume connection capacity. Keep one worker warm
/// for a stream of calls and grow only when every worker already has work.
pub(super) struct Pool {
    listener: Arc<Listener>,
    rules: Arc<Deletes>,
    limit: usize,
    stack: usize,
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    queue: VecDeque<(Call, Remove)>,
    running: usize,
    workers: usize,
}

impl Pool {
    pub fn new(
        listener: Arc<Listener>,
        rules: Arc<Deletes>,
        limit: usize,
        stack: usize,
    ) -> Arc<Self> {
        Arc::new(Self {
            listener,
            rules,
            limit,
            stack,
            state: Mutex::default(),
            ready: Condvar::new(),
        })
    }

    /// False if the caller must get a resource error instead of being queued.
    pub fn enqueue(self: &Arc<Self>, call: Call, remove: Remove) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.running + state.queue.len() >= self.limit {
            return false;
        }
        state.queue.push_back((call, remove));
        if state.running + state.queue.len() > state.workers && state.workers < self.limit {
            let pool = self.clone();
            match std::thread::Builder::new()
                .stack_size(self.stack)
                .spawn(move || pool.work())
            {
                Ok(_) => state.workers += 1,
                Err(_) if state.running == state.workers => {
                    state.queue.pop_back();
                    return false;
                }
                Err(_) => {}
            }
        }
        drop(state);
        self.ready.notify_one();
        true
    }

    fn work(&self) {
        while let Some((call, remove)) = self.take() {
            let answer = self.rules.evaluate(&self.listener, call, remove);
            // Mark this worker available before waking the caller. A serial
            // caller's next notification doesn't need to create a new worker.
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .running -= 1;
            if let Some(answer) = answer {
                self.listener.answer(call.id, answer);
            }
        }
    }

    fn take(&self) -> Option<(Call, Remove)> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(job) = state.queue.pop_front() {
                state.running += 1;
                return Some(job);
            }
            // Retire idle burst capacity, but never retire the last worker.
            if state.workers == 1 {
                state = self
                    .ready
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            } else {
                let (next, wait) = self
                    .ready
                    .wait_timeout(state, Duration::from_secs(2))
                    .unwrap_or_else(PoisonError::into_inner);
                state = next;
                if wait.timed_out() && state.queue.is_empty() && state.workers > 1 {
                    state.workers -= 1;
                    return None;
                }
            }
        }
    }
}
