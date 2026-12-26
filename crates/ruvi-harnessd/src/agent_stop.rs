//! Ends an agent's backend without waiting for its turn. The turn holds the
//! backend's lock until it ends, which may take as long as the turn may last.

use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::backend::{AgentBackend, CancelHandle};

/// A backend shared by the turn that runs on it and whoever stops it.
pub type SharedBackend = Arc<Mutex<Box<dyn AgentBackend + Send>>>;

/// How long a cancelled turn has to end by itself, and so report what it
/// spent, before its process is killed.
const STOP_GRACE: Duration = Duration::from_secs(1);

/// Cancels the turn in flight and shuts `backend` down, killing its process
/// when that takes longer than [`STOP_GRACE`].
pub fn end_backend(backend: &SharedBackend, cancel: &CancelHandle) {
    let (done, ended) = mpsc::channel();
    let (shared, turn) = (Arc::clone(backend), cancel.clone());
    // On its own thread: an agent that does not read its stdin blocks the
    // cancel, and a question the user has not answered keeps the turn's lock
    // even after the process is gone.
    thread::spawn(move || {
        let _ = turn.send();
        let _ = shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shutdown();
        let _ = done.send(());
    });
    if ended.recv_timeout(STOP_GRACE).is_err() {
        cancel.kill();
    }
}

#[cfg(test)]
#[path = "agent_stop_tests.rs"]
mod tests;
