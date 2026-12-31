//! The requests for folders of the code map that an agent works on, or will
//! (harness decision `0115`). The user may close the window while one still
//! reads the code or waits for the one before, and no agent may start then.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::chats::ChatKey;

type Requests = Vec<(ChatKey, Arc<AtomicBool>)>;

/// The requests that have no answer yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct Organizing(Arc<Mutex<Requests>>);

/// One request, from its first step to its answer.
pub(crate) struct Request<'a> {
    all: &'a Organizing,
    stopped: Arc<AtomicBool>,
}

impl Organizing {
    fn lock(&self) -> MutexGuard<'_, Requests> {
        // A panic while holding the lock leaves the list usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A request for the project of `key` comes in.
    pub(crate) fn enter(&self, key: &ChatKey) -> Request<'_> {
        let stopped = Arc::new(AtomicBool::new(false));
        self.lock().push((key.clone(), Arc::clone(&stopped)));
        Request { all: self, stopped }
    }

    /// Nobody wants the requests for the project of `key` any more.
    pub(crate) fn stop(&self, key: &ChatKey) {
        for (_, stopped) in self.lock().iter().filter(|(of, _)| of == key) {
            stopped.store(true, Ordering::Release);
        }
    }
}

impl Request<'_> {
    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        let mut all = self.all.lock();
        all.retain(|(_, one)| !Arc::ptr_eq(one, &self.stopped));
    }
}

#[cfg(test)]
#[path = "organizing_tests.rs"]
mod tests;
