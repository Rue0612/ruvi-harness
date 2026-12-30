//! Platform-independent lock-free atomic slot limiter.
//!
//! Tracks up to `max` concurrent holders with an [`AtomicUsize`] compare-and-swap
//! loop and releases each slot automatically when its [`SlotGuard`] is dropped.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Lock-free concurrency limiter capping simultaneous slot holders at `max`.
#[derive(Clone, Debug)]
pub struct SlotLimiter {
    active: Arc<AtomicUsize>,
    max: usize,
}

impl SlotLimiter {
    /// Creates a limiter permitting at most `max` simultaneous slots.
    #[must_use]
    pub fn new(max: usize) -> Self {
        Self {
            active: Arc::default(),
            max,
        }
    }

    /// Attempts to reserve one active slot. Returns `None` when the cap has
    /// been reached.
    #[must_use]
    pub fn try_acquire(&self) -> Option<SlotGuard> {
        let mut current = self.active.load(Ordering::Acquire);
        loop {
            if current >= self.max {
                return None;
            }
            match self.active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(SlotGuard {
                        active: Arc::clone(&self.active),
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }

    /// Number of currently active slots.
    #[must_use]
    pub fn active(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }
}

/// RAII guard decrementing the active slot counter on [`Drop`].
#[derive(Debug)]
pub struct SlotGuard {
    active: Arc<AtomicUsize>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::thread;

    use super::*;

    #[test]
    fn enforces_cap_and_releases_on_drop() {
        let limiter = SlotLimiter::new(2);
        assert_eq!(limiter.active(), 0);

        let first = limiter.try_acquire().expect("first slot");
        assert_eq!(limiter.active(), 1);

        let second = limiter.try_acquire().expect("second slot");
        assert_eq!(limiter.active(), 2);
        assert!(limiter.try_acquire().is_none());
        assert_eq!(limiter.active(), 2);

        drop(first);
        assert_eq!(limiter.active(), 1);

        let third = limiter.try_acquire().expect("reacquired slot");
        assert_eq!(limiter.active(), 2);
        assert!(limiter.try_acquire().is_none());

        drop(second);
        drop(third);
        assert_eq!(limiter.active(), 0);
    }

    #[test]
    fn zero_cap_always_rejects() {
        let limiter = SlotLimiter::new(0);
        assert!(limiter.try_acquire().is_none());
        assert_eq!(limiter.active(), 0);
    }

    #[test]
    fn clone_shares_slot_accounting() {
        let limiter = SlotLimiter::new(1);
        let cloned = limiter.clone();

        let guard = limiter.try_acquire().expect("slot from original");
        assert_eq!(cloned.active(), 1);
        assert!(cloned.try_acquire().is_none());

        drop(guard);
        assert_eq!(cloned.active(), 0);
        let second = cloned.try_acquire().expect("slot from clone");
        assert_eq!(limiter.active(), 1);
        drop(second);
        assert_eq!(limiter.active(), 0);
    }

    #[test]
    fn concurrent_acquires_never_exceed_cap() {
        const CAP: usize = 4;
        const THREADS: usize = 16;

        let limiter = SlotLimiter::new(CAP);
        let start = Arc::new(Barrier::new(THREADS));
        let hold = Arc::new(Barrier::new(THREADS));

        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let limiter = limiter.clone();
                let start = Arc::clone(&start);
                let hold = Arc::clone(&hold);
                thread::spawn(move || {
                    start.wait();
                    let guard = limiter.try_acquire();
                    let acquired = guard.is_some();
                    assert!(limiter.active() <= CAP);
                    hold.wait();
                    drop(guard);
                    acquired
                })
            })
            .collect();

        let acquired_count = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|&acquired| acquired)
            .count();
        assert_eq!(acquired_count, CAP);
        assert_eq!(limiter.active(), 0);
    }
}
