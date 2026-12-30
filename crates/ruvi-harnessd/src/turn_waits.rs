//! The commands of one agent that wait for their turn (decision `0123`): what
//! the map and the chat say about them, and how long the agent's turn stood
//! still for them, which its time limit does not count.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::agent_activity::{Changes, one_line};
use crate::agent_confirm::SUMMARY_LIMIT;
use crate::agent_turn_asks::TurnAsks;

#[derive(Debug, Default)]
struct Waiting {
    last: u64,
    /// The commands that wait now, the first one first.
    commands: Vec<(u64, String)>,
    /// Since when at least one waits.
    since: Option<Instant>,
    /// How long one waited before that.
    before: Duration,
}

/// What of one agent waits for its turn.
#[derive(Debug, Default)]
pub struct TurnWaits {
    waiting: Mutex<Waiting>,
    changes: Arc<Changes>,
    asks: Arc<TurnAsks>,
}

/// One command that waits, until it drops.
#[derive(Debug)]
#[must_use]
pub struct Waits<'a> {
    waits: &'a TurnWaits,
    number: u64,
}

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        let mut waiting = self.waits.lock();
        waiting
            .commands
            .retain(|(number, _)| *number != self.number);
        if waiting.commands.is_empty()
            && let Some(since) = waiting.since.take()
        {
            waiting.before += since.elapsed();
        }
        drop(waiting);
        self.waits.changes.tell();
    }
}

impl TurnWaits {
    /// The waits of an agent whose turns open `asks`, told to `changes`.
    #[must_use]
    pub fn new(changes: Arc<Changes>, asks: Arc<TurnAsks>) -> Self {
        Self {
            waiting: Mutex::default(),
            changes,
            asks,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `command` waits until the returned guard drops. The user reads it in the
    /// chat too.
    pub fn enter(&self, command: &str) -> Waits<'_> {
        let command = one_line(command, SUMMARY_LIMIT);
        self.asks.tell(format!("`{command}` waits for its turn"));
        let mut waiting = self.lock();
        waiting.last += 1;
        let number = waiting.last;
        waiting.commands.push((number, command));
        waiting.since.get_or_insert_with(Instant::now);
        drop(waiting);
        self.changes.tell();
        Waits {
            waits: self,
            number,
        }
    }

    /// What waits now, in one line.
    #[must_use]
    pub fn now(&self) -> Option<String> {
        let waiting = self.lock();
        let (_, command) = waiting.commands.first()?;
        Some(format!("in line: {command}"))
    }

    /// How long something waited so far.
    #[must_use]
    pub fn total(&self) -> Duration {
        let waiting = self.lock();
        waiting.before
            + waiting
                .since
                .map_or(Duration::ZERO, |since| since.elapsed())
    }
}

#[cfg(test)]
#[path = "turn_waits_tests.rs"]
mod tests;
