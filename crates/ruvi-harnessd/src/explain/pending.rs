//! Explanations waiting for their agent's turn, so the user can cancel one
//! before it runs.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type Flags = HashMap<String, Arc<AtomicBool>>;

/// Waiting explanations by the caller's request id.
#[derive(Clone, Default)]
pub struct PendingExplains(Arc<Mutex<Flags>>);

impl PendingExplains {
    fn lock(&self) -> MutexGuard<'_, Flags> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers `request` until the returned guard drops, so it is
    /// forgotten on every way out, errors included.
    #[must_use]
    pub fn register(&self, request: &str) -> PendingExplain {
        let flag = Arc::new(AtomicBool::new(false));
        self.lock().insert(request.to_owned(), Arc::clone(&flag));
        PendingExplain {
            pending: self.clone(),
            request: request.to_owned(),
            flag,
        }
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

/// One registered request; dropping it forgets the request.
pub struct PendingExplain {
    pending: PendingExplains,
    request: String,
    flag: Arc<AtomicBool>,
}

impl PendingExplain {
    /// The flag that turns `true` when the request is cancelled.
    #[must_use]
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.flag)
    }
}

impl Drop for PendingExplain {
    fn drop(&mut self) {
        let mut flags = self.pending.lock();
        // A later request that reused the id keeps its own entry.
        if flags
            .get(&self.request)
            .is_some_and(|flag| Arc::ptr_eq(flag, &self.flag))
        {
            flags.remove(&self.request);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cancel reaches a registered request, and nothing is left once its
    /// guard drops, so a late cancel says the request no longer waits.
    #[test]
    fn cancel_reaches_a_request_until_its_guard_drops() {
        let pending = PendingExplains::default();
        let guard = pending.register("r");
        assert!(pending.cancel("r"));
        assert!(guard.flag().load(Ordering::Acquire));
        drop(guard);
        assert!(!pending.cancel("r"));
    }

    /// Two requests with one id: the first one ending must not forget the
    /// second, or the second could no longer be cancelled.
    #[test]
    fn an_older_guard_does_not_forget_a_newer_request() {
        let pending = PendingExplains::default();
        let older = pending.register("r");
        let newer = pending.register("r");
        drop(older);
        assert!(pending.cancel("r"));
        assert!(newer.flag().load(Ordering::Acquire));
    }
}
