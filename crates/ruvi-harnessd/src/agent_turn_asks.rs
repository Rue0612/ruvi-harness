//! Carries a question from the agent's MCP socket to the user of the running
//! turn (harness decision `0031`).
//!
//! Tools called over MCP run on the socket's own threads, but only the turn
//! holds the connection to the client that can ask. While a turn runs it
//! opens its [`TurnAsks`]; outside a turn no question is answered.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use crate::agent_team::{TeamChoice, TeamQuestion};

/// One agent or a team? And where the answer goes.
#[derive(Debug)]
struct Ask {
    question: TeamQuestion,
    answer: Sender<Option<TeamChoice>>,
}

/// Where one agent's tools ask the user of the current turn.
#[derive(Debug, Default)]
pub struct TurnAsks {
    turn: Mutex<Option<Sender<Ask>>>,
    stopped: AtomicBool,
}

impl TurnAsks {
    /// Asks the running turn whether one agent or a team does the work, and
    /// waits for the answer. `None`, no choice, when no turn runs, when the
    /// turn ended before the answer came, and once the agent was stopped.
    #[must_use]
    pub fn choose(&self, question: TeamQuestion) -> Option<TeamChoice> {
        let (answer, wait) = mpsc::channel();
        // The lock ends here: the turn must be able to end while this waits.
        self.turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()?
            .send(Ask { question, answer })
            .ok()?;
        let choice = wait.recv().ok()?;
        choice.filter(|_| !self.stopped.load(Ordering::Acquire))
    }

    /// Makes every answer from now on count for nothing, also to a question the user still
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
    /// Answers each question with `choose`, one at a time, until the turn
    /// ends. A choice made after that does not count.
    pub fn answer_with(self, mut choose: impl FnMut(&TeamQuestion) -> Option<TeamChoice>) {
        let ended = || self.ended.load(Ordering::Acquire);
        for ask in &self.receiver {
            let choice = (!ended()).then(|| choose(&ask.question)).flatten();
            // The tool's thread may be gone with its agent, so a failed send
            // is fine.
            let _ = ask.answer.send(choice.filter(|_| !ended()));
        }
    }
}

#[cfg(test)]
#[path = "agent_turn_asks_tests.rs"]
mod tests;
