//! Carries a question from the agent's MCP socket to the user of the running
//! turn (harness decision `0015`).
//!
//! Tools called over MCP run on the socket's own threads, but only the turn
//! holds the connection to the client that can ask. While a turn runs it
//! opens its [`TurnAsks`]; outside a turn every question is a no.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use crate::backend::permission::{PermissionDecision, PermissionRequest};

/// One question and where its answer goes.
#[derive(Debug)]
struct Ask {
    request: PermissionRequest,
    answer: Sender<PermissionDecision>,
}

/// Where one agent's tools ask the user of the current turn.
#[derive(Debug, Default)]
pub struct TurnAsks {
    turn: Mutex<Option<Sender<Ask>>>,
    stopped: AtomicBool,
}

impl TurnAsks {
    /// Asks the running turn and waits for the answer. No turn, or a turn
    /// that ended before the answer came, is a no. So is every answer once
    /// the agent was stopped.
    #[must_use]
    pub fn ask(&self, request: PermissionRequest) -> PermissionDecision {
        let (answer, wait) = mpsc::channel();
        let sent = self
            .turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|turn| turn.send(Ask { request, answer }).is_ok());
        if !sent {
            return PermissionDecision::Deny;
        }
        let decision = wait.recv().unwrap_or(PermissionDecision::Deny);
        if self.stopped.load(Ordering::Acquire) {
            return PermissionDecision::Deny;
        }
        decision
    }

    /// Makes every answer from now on a no, also to a question the user still
    /// sees: the agent was stopped.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    /// Opens the questions for one turn, until the guard drops.
    #[must_use]
    pub fn open(&self) -> (OpenAsks<'_>, IncomingAsks) {
        let (sender, receiver) = mpsc::channel();
        *self.turn.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
        let ended = Arc::new(AtomicBool::new(false));
        let open = OpenAsks {
            asks: self,
            ended: Arc::clone(&ended),
        };
        (open, IncomingAsks { receiver, ended })
    }
}

/// Keeps a turn's questions open; dropping it ends them.
#[derive(Debug)]
pub struct OpenAsks<'a> {
    asks: &'a TurnAsks,
    ended: Arc<AtomicBool>,
}

impl Drop for OpenAsks<'_> {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Release);
        self.asks
            .turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

/// The questions of one turn, in the order they came.
#[derive(Debug)]
pub struct IncomingAsks {
    receiver: Receiver<Ask>,
    ended: Arc<AtomicBool>,
}

impl IncomingAsks {
    /// Answers each question with `decide`, one at a time, until the turn
    /// ends. A yes given after that is a no.
    pub fn answer_with(self, mut decide: impl FnMut(&PermissionRequest) -> PermissionDecision) {
        let ended = || self.ended.load(Ordering::Acquire);
        for ask in &self.receiver {
            let mut decision = PermissionDecision::Deny;
            if !ended() {
                decision = decide(&ask.request);
            }
            if ended() {
                decision = PermissionDecision::Deny;
            }
            // The tool's thread may be gone with its agent.
            let _ = ask.answer.send(decision);
        }
    }
}

#[cfg(test)]
#[path = "agent_turn_asks_tests.rs"]
mod tests;
