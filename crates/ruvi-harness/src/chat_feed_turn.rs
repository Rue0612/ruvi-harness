//! The blocks of one turn that the daemon keeps (harness decision `0077`).
//!
//! Every Ruvi that shows the turn gives its blocks the same names: the
//! turn's key, and their number in it. So one that shows it again, from its
//! start, finds the blocks the chat has already and only adds the rest.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ruvi_plugin_sdk::protocol::ChatBlockKind;

use super::{Feed, KEPT_BLOCKS, Origin, State};

/// How many numbers each part of a turn has: what it shows as it runs, then
/// its questions, then its end. A question has a number of its own because
/// the daemon doesn't keep all of them, and the end because a turn cut by
/// Ruvi ends before all of it was shown.
const PART: u64 = 1 << 32;
const QUESTIONS: u64 = PART;
const END: u64 = 2 * PART;

/// Names the blocks of one turn.
pub(super) struct TurnBlocks {
    key: String,
    next: AtomicU64,
}

impl TurnBlocks {
    /// The name of its next block.
    pub(super) fn name(&self) -> Origin {
        (self.key.clone(), self.next.fetch_add(1, Ordering::Relaxed))
    }
}

/// Where a chat has a block.
pub(super) enum Place {
    At(u64),
    /// It had it, and dropped it for later ones.
    Dropped,
    Nowhere,
}

impl State {
    pub(super) fn place_of(&self, name: &Origin) -> Place {
        let mut origins = self.origins.iter().rev();
        if let Some((id, _)) = origins.find(|(_, origin)| *origin == name) {
            return Place::At(*id);
        }
        let later = |origin: &Origin| {
            origin.0 == name.0 && origin.1 > name.1 && origin.1 / PART == name.1 / PART
        };
        // One that is missing in a chat that is not full was never saved.
        if self.last_id >= KEPT_BLOCKS && self.origins.values().any(later) {
            Place::Dropped
        } else {
            Place::Nowhere
        }
    }
}

impl Feed {
    /// The same chat, for the turn that the daemon named `key`.
    #[must_use]
    pub fn of_turn(&self, key: &str) -> Self {
        let turn = TurnBlocks {
            key: key.to_owned(),
            next: AtomicU64::new(1),
        };
        Self {
            turn: Some(Arc::new(turn)),
            ..self.clone()
        }
    }

    /// The turn ended: the blocks from now on say how.
    pub fn at_end(&self) {
        if let Some(turn) = &self.turn {
            turn.next.store(END, Ordering::Relaxed);
        }
    }

    /// Shows question `ask` of the turn and returns its block. When it
    /// `waits` the user has to answer it; otherwise a block that is there
    /// may already say how it was answered, and stays as it is.
    pub fn question(&self, ask: u64, kind: ChatBlockKind, text: &str, waits: bool) -> u64 {
        let mut state = self.lock();
        let name = self.turn.as_ref();
        let name = name.map(|turn| (turn.key.clone(), QUESTIONS + ask));
        if let Some(name) = &name
            && !waits
            && let Place::At(id) = state.place_of(name)
        {
            self.end_stream(&mut state);
            return id;
        }
        self.named(&mut state, name, (kind, text), None, waits)
    }

    /// This Ruvi sent the turn's message, so it follows the turn itself.
    pub fn mark_sent(&self) {
        if let (Some(keep), Some(turn)) = (&self.keep, &self.turn) {
            keep.saver.mark_sent(&turn.key);
        }
    }

    /// Whether this Ruvi sent the turn's message, from any of its tabs.
    #[must_use]
    pub fn was_sent_here(&self) -> bool {
        let both = self.keep.as_ref().zip(self.turn.as_ref());
        both.is_some_and(|(keep, turn)| keep.saver.was_sent(&turn.key))
    }

    /// Has the daemon forget the turn once all its blocks are saved.
    pub fn confirm(&self) {
        self.flush();
        if let (Some(keep), Some(turn)) = (&self.keep, &self.turn) {
            keep.saver.turn_saved(&keep.target, &turn.key);
        }
    }
}

#[cfg(test)]
#[path = "chat_feed_turn_tests.rs"]
mod tests;
