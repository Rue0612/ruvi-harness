//! Ends an agent's backend without waiting for its turn. The turn holds the
//! backend's lock until it ends, which may take as long as the turn may last.

use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use ruvi_harness_sandbox::{KillSwitchCallback, RunStop, ScanVerdict};

use crate::agent_memory_search::AgentNotes;
use crate::backend::{AgentBackend, BackendError, CancelHandle};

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

/// Asks the turn in flight to end, and waits at most [`STOP_GRACE`] for the
/// request to be written. One that takes longer stays queued and counts as
/// asked: only a stop kills the agent.
pub fn cancel_turn(cancel: &CancelHandle) -> Result<(), BackendError> {
    let (done, sent) = mpsc::channel();
    let turn = cancel.clone();
    thread::spawn(move || {
        let _ = done.send(turn.send());
    });
    sent.recv_timeout(STOP_GRACE).unwrap_or(Ok(()))
}

/// Cancels the turn in flight and closes the backend's input, ends the
/// agent's `commands`, and kills its process after [`STOP_GRACE`]. Does not
/// wait: an agent that does not read its stdin blocks the cancel.
pub fn cut_off(cancel: &CancelHandle, commands: &RunStop) {
    commands.stop();
    let turn = cancel.clone();
    thread::spawn(move || {
        let _ = turn.send();
        turn.close_transport();
    });
    let process = cancel.clone();
    thread::spawn(move || {
        thread::sleep(STOP_GRACE);
        process.kill();
    });
}

/// The proxy's kill-switch callback: a canary or a registered secret cuts
/// the agent off, anything else that looks like a secret cancels its turn.
/// It never holds up the proxy.
pub fn kill_switch(
    agent_id: String,
    kill_target: Arc<Mutex<Option<CancelHandle>>>,
    commands: RunStop,
    notes: Option<Arc<AgentNotes>>,
) -> KillSwitchCallback {
    Arc::new(move |verdict| {
        eprintln!(
            "ruvi-harnessd: security kill-switch triggered for agent `{agent_id}`: {}",
            verdict_summary(verdict)
        );
        let target = kill_target
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(cancel) = target else { return };
        if matches!(
            verdict,
            ScanVerdict::CanaryTriggered { .. } | ScanVerdict::RegisteredSecret
        ) {
            cut_off(&cancel, &commands);
            // Nothing it wrote reaches another task any more.
            if let Some(notes) = notes.clone() {
                thread::spawn(move || notes.quarantine());
            }
        } else {
            thread::spawn(move || cancel.send());
        }
    })
}

fn verdict_summary(verdict: &ScanVerdict) -> &'static str {
    match verdict {
        ScanVerdict::Clean => "clean",
        ScanVerdict::CanaryTriggered { .. } => "canary token exfiltration",
        ScanVerdict::RegisteredSecret => "registered secret exfiltration",
        ScanVerdict::SecretPattern { kind } => kind,
    }
}

#[cfg(test)]
#[path = "agent_stop_tests.rs"]
mod tests;
