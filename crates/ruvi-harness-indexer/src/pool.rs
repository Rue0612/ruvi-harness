//! Persistent `std`-only worker pool for `ruvi-harness-indexer`.
//!
//! Lazily starts up to [`MAX_PART_THREADS`] worker threads with
//! [`PARSE_STACK_BYTES`] stacks and reuses them across both intra-file parts
//! ([`crate::parts`]) and cross-file pipelining ([`crate::run`]). Every work
//! unit invalidates `proc_macro2`'s thread-local span table before returning so
//! parsed source text never accumulates on reused threads.

use std::cell::Cell;
use std::collections::VecDeque;
use std::num::NonZero;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

use crate::run::PARSE_STACK_BYTES;
use crate::split::MAX_PART_THREADS;

/// Name of every persistent pool worker thread.
const WORKER_THREAD_NAME: &str = "indexer-worker";

thread_local! {
    /// Whether the current thread is a worker owned by [`WorkerPool`].
    static IN_WORKER: Cell<bool> = const { Cell::new(false) };
}

/// One boxed work unit executed on a pool worker.
type Job = Box<dyn FnOnce() + Send + 'static>;

/// Shared queue state synchronized between callers and pool workers.
#[derive(Default)]
struct QueueState {
    jobs: VecDeque<Job>,
    shutdown: bool,
}

/// Shared synchronization handle held by the pool and each worker thread.
struct Shared {
    state: Mutex<QueueState>,
    available: Condvar,
}

/// Drop guard that clears `proc_macro2`'s thread-local span table at the end
/// of every work unit, even if unwinding occurs.
pub(crate) struct SpanResetGuard;

impl Drop for SpanResetGuard {
    fn drop(&mut self) {
        proc_macro2::extra::invalidate_current_thread_spans();
    }
}

/// Persistent worker pool backed by fixed-stack OS threads.
pub struct WorkerPool {
    shared: Arc<Shared>,
    handles: Vec<JoinHandle<()>>,
}

impl WorkerPool {
    /// Starts a pool with up to `count` worker threads, each with a
    /// [`PARSE_STACK_BYTES`] stack. If the OS refuses to spawn some or all
    /// threads, the pool keeps the ones that started (and falls back to
    /// running inline if none started).
    #[must_use]
    pub fn new(count: usize) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(QueueState::default()),
            available: Condvar::new(),
        });
        let mut handles = Vec::with_capacity(count);
        for _ in 0..count {
            let worker_shared = Arc::clone(&shared);
            let spawned = thread::Builder::new()
                .name(WORKER_THREAD_NAME.to_owned())
                .stack_size(PARSE_STACK_BYTES)
                .spawn(move || worker_loop(&worker_shared));
            if let Ok(handle) = spawned {
                handles.push(handle);
            }
        }
        Self { shared, handles }
    }

    /// Number of live worker threads in this pool.
    #[cfg(test)]
    #[must_use]
    pub fn worker_ids(&self) -> Vec<thread::ThreadId> {
        self.handles
            .iter()
            .map(|handle| handle.thread().id())
            .collect()
    }

    /// Submits a work unit to the pool. If the pool has no worker threads,
    /// executes the job inline on the calling thread.
    pub fn submit<F>(&self, job: F)
    where
        F: FnOnce() + Send + 'static,
    {
        if self.handles.is_empty() {
            let _guard = SpanResetGuard;
            job();
            return;
        }
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.jobs.push_back(Box::new(job));
        self.shared.available.notify_one();
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.shutdown = true;
            self.shared.available.notify_all();
        }
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

/// Runs jobs from `shared` until shutdown, resetting `proc_macro2` spans after
/// every work unit. A job that panics ends alone: its caller sees no answer,
/// and the worker goes on, because queued jobs would wait forever without it.
fn worker_loop(shared: &Shared) {
    IN_WORKER.with(|flag| flag.set(true));
    loop {
        let job = {
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while state.jobs.is_empty() && !state.shutdown {
                state = shared
                    .available
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            if let Some(job) = state.jobs.pop_front() {
                job
            } else if state.shutdown {
                return;
            } else {
                continue;
            }
        };
        let _guard = SpanResetGuard;
        let _ = catch_unwind(AssertUnwindSafe(job));
    }
}

/// How many worker threads this process uses: the machine's parallelism, at
/// most [`MAX_PART_THREADS`]. Queried once per process.
#[must_use]
pub fn worker_count() -> usize {
    static WORKERS: OnceLock<usize> = OnceLock::new();
    *WORKERS.get_or_init(|| {
        thread::available_parallelism()
            .map_or(1, NonZero::get)
            .min(MAX_PART_THREADS)
    })
}

/// Lazily initialized process-wide worker pool.
#[must_use]
pub fn global() -> &'static WorkerPool {
    static POOL: OnceLock<WorkerPool> = OnceLock::new();
    POOL.get_or_init(|| WorkerPool::new(worker_count()))
}

/// Whether the current thread is a worker inside [`WorkerPool`].
#[must_use]
pub fn is_worker_thread() -> bool {
    IN_WORKER.with(Cell::get)
}
