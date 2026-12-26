//! Ends Zone C runs from another thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};

/// How many of a run's output pipes closed, and the signal its waiter
/// sleeps on.
pub(crate) type PipesClosed = (Mutex<u8>, Condvar);

/// Ends the Zone C runs it was given to, those in flight and any later one.
/// Clones share the same stop.
#[derive(Clone, Debug, Default)]
pub struct RunStop(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    stopped: AtomicBool,
    runs: Mutex<Vec<Weak<PipesClosed>>>,
}

impl RunStop {
    /// Kills every run in flight, without waiting for them to be gone.
    pub fn stop(&self) {
        self.0.stopped.store(true, Ordering::Release);
        let runs = std::mem::take(&mut *self.0.runs.lock().unwrap_or_else(PoisonError::into_inner));
        for run in runs.iter().filter_map(Weak::upgrade) {
            // Under the waiter's lock, so it either sees the stop before it
            // sleeps or is woken by this.
            let _closed = run.0.lock().unwrap_or_else(PoisonError::into_inner);
            run.1.notify_all();
        }
    }

    /// `true` once [`Self::stop`] was called.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }

    /// Wakes the waiter of `run` on a stop. The waiter must look at
    /// [`Self::is_stopped`] after this and before it sleeps.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn watch(&self, run: &Arc<PipesClosed>) {
        let mut runs = self.0.runs.lock().unwrap_or_else(PoisonError::into_inner);
        runs.retain(|run| run.strong_count() > 0);
        runs.push(Arc::downgrade(run));
    }
}

#[cfg(test)]
#[path = "run_stop_tests.rs"]
mod tests;
