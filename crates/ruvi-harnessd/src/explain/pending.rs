//! Explanations waiting for their agent's turn, so the user can cancel one
//! before it runs.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Waiting explanations by the caller's request id.
#[derive(Clone, Default)]
pub struct PendingExplains(Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>);

impl PendingExplains {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<AtomicBool>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers `request`; the flag turns `true` when it is cancelled.
    #[must_use]
    pub fn register(&self, request: &str) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        self.lock().insert(request.to_owned(), Arc::clone(&flag));
        flag
    }

    /// Forgets `request` once it has run or failed.
    pub fn finish(&self, request: &str) {
        self.lock().remove(request);
    }

    /// Cancels `request`; `false` when no such request waits.
    #[must_use]
    pub fn cancel(&self, request: &str) -> bool {
        self.lock().get(request).is_some_and(|flag| {
            flag.store(true, Ordering::Release);
            true
        })
    }
}

impl fmt::Debug for PendingExplains {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PendingExplains")
    }
}
