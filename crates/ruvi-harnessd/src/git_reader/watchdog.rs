//! A wall-clock guard for one reader process.
//!
//! The watchdog thread owns the child. While a request is armed, it kills the
//! child when the deadline passes, so a git blocked forever (for example on a
//! FIFO planted in the objects directory) cannot hold a daemon thread: the
//! blocked read sees end of file instead. Dropping the watchdog kills the
//! child; [`Watchdog::finish`] waits for it to exit (still under the
//! deadline) and answers its status.

use std::io;
use std::process::ExitStatus;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::Running;

/// How often [`Watchdog::finish`] checks whether the child exited.
const EXIT_POLL: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Stop {
    /// Keep watching.
    #[default]
    Running,
    /// Wait for the child to exit by itself (until the deadline).
    Wait,
    /// Kill the child now.
    Kill,
}

#[derive(Default)]
struct State {
    deadline: Option<Instant>,
    stop: Stop,
    expired: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How a finished child ended.
#[derive(Debug)]
pub struct Finished {
    /// Its exit status, or why there is none: it never started, or it could
    /// not be waited for.
    pub status: io::Result<ExitStatus>,
    /// Whether it was killed for passing its deadline.
    pub expired: bool,
}

/// Owns one child process and kills it at its deadline.
pub struct Watchdog {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<io::Result<ExitStatus>>>,
}

impl Watchdog {
    /// Starts watching `child` (disarmed).
    pub fn spawn(child: Running) -> Self {
        let shared = Arc::new(Shared::default());
        let watcher = Arc::clone(&shared);
        let thread = std::thread::spawn(move || watch(&watcher, child));
        Self {
            shared,
            thread: Some(thread),
        }
    }

    /// Kills the child unless [`Watchdog::disarm`] comes within `timeout`.
    pub fn arm(&self, timeout: Duration) {
        self.update(|state| state.deadline = Some(Instant::now() + timeout));
    }

    /// Cancels the deadline.
    pub fn disarm(&self) {
        self.update(|state| state.deadline = None);
    }

    /// Whether the child was killed for passing its deadline.
    pub fn expired(&self) -> bool {
        self.shared.lock().expired
    }

    /// Waits for the child to exit (killing it at the armed deadline).
    pub fn finish(mut self) -> Finished {
        let status = self.stop(Stop::Wait).unwrap_or_else(no_status);
        Finished {
            status,
            expired: self.expired(),
        }
    }

    fn stop(&mut self, how: Stop) -> Option<io::Result<ExitStatus>> {
        self.update(|state| state.stop = how);
        self.thread.take()?.join().ok()
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.shared.lock());
        self.shared.wake.notify_all();
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop(Stop::Kill);
    }
}

/// The answer when the thread that watches is gone.
fn no_status() -> io::Result<ExitStatus> {
    Err(io::Error::other("nobody waited for it"))
}

fn watch(shared: &Shared, mut child: Running) -> io::Result<ExitStatus> {
    let mut guard = shared.lock();
    loop {
        let state = &mut *guard;
        let now = Instant::now();
        if state.deadline.is_some_and(|deadline| now >= deadline) {
            state.expired = true;
            break;
        }
        match state.stop {
            Stop::Kill => break,
            Stop::Wait => match child.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) => guard = wait(shared, guard, Some(EXIT_POLL)),
                Err(_) => break,
            },
            Stop::Running => {
                let left = state.deadline.map(|deadline| deadline - now);
                guard = wait(shared, guard, left);
            }
        }
    }
    drop(guard);
    let _ = child.kill();
    child.wait()
}

fn wait<'a>(
    shared: &'a Shared,
    guard: MutexGuard<'a, State>,
    timeout: Option<Duration>,
) -> MutexGuard<'a, State> {
    match timeout {
        Some(timeout) => {
            shared
                .wake
                .wait_timeout(guard, timeout)
                .unwrap_or_else(PoisonError::into_inner)
                .0
        }
        None => shared
            .wake
            .wait(guard)
            .unwrap_or_else(PoisonError::into_inner),
    }
}
