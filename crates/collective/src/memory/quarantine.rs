//! What happens to the notes of an agent that broke a rule
//! (`docs/memory-design.md` §4, decision `0154`): no agent gets them, and
//! they go when the user says so. One that the user never kept also goes when
//! they don't answer.

use std::collections::BTreeMap;

use crate::memory::events::{EventKind, PurgeReason};
use crate::memory::provenance::Provenance;
use crate::memory::store::{Memory, MemoryError, StoredNote};

/// Days with activity that the user has to read a quarantined note they never
/// kept, before it is deleted.
pub const QUARANTINE_DAYS: usize = 7;

/// The sessions whose notes no agent gets, and when each was first stopped.
#[derive(Debug, Default)]
pub(super) struct Quarantined(BTreeMap<String, u64>);

impl Quarantined {
    /// Counts from the first time: a second alarm gives no more days.
    pub(super) fn add(&mut self, session: String, at_ms: u64) {
        self.0.entry(session).or_insert(at_ms);
    }

    /// Whether a note from `provenance` is quarantined.
    pub(super) fn has(&self, provenance: &Provenance) -> bool {
        self.since(provenance).is_some()
    }

    fn since(&self, provenance: &Provenance) -> Option<u64> {
        let Provenance::Agent { session_id, .. } = provenance else {
            return None;
        };
        self.0.get(session_id).copied()
    }
}

impl Memory {
    /// Stops serving every note of an agent's session, those it writes later
    /// included.
    ///
    /// # Errors
    /// The log can't be written. The notes are quarantined here even so.
    pub fn quarantine(&mut self, at_ms: u64, session_id: &str) -> Result<(), MemoryError> {
        self.quarantined.add(session_id.to_owned(), at_ms);
        for note in self.notes.values_mut() {
            note.status.quarantined = self.quarantined.has(&note.frontmatter.provenance);
        }
        let agent_session = session_id.to_owned();
        self.log
            .append(at_ms, EventKind::Quarantined { agent_session })?;
        Ok(())
    }

    /// Whether no agent gets the notes of this session any more.
    #[must_use]
    pub fn is_stopped(&self, session_id: &str) -> bool {
        self.quarantined.0.contains_key(session_id)
    }

    /// The days with activity that the user still has to read `note` before it
    /// is deleted. `None` for a note that isn't quarantined, and for one that
    /// the user said yes to, which only they delete.
    #[must_use]
    pub fn days_to_answer(&self, note: &StoredNote) -> Option<usize> {
        let since = self.quarantined.since(&note.frontmatter.provenance)?;
        let passed = self
            .history
            .active_days_after(since.max(note.created_at_ms));
        (!note.status.user_confirmed).then(|| QUARANTINE_DAYS.saturating_sub(passed))
    }

    /// Deletes the quarantined notes that the user never kept and had
    /// [`QUARANTINE_DAYS`] to read, and returns their ids.
    ///
    /// # Errors
    /// A note can't be deleted. Those before it are.
    pub fn purge_unanswered(&mut self, at_ms: u64) -> Result<Vec<String>, MemoryError> {
        let late = self
            .notes()
            .filter(|note| self.days_to_answer(note) == Some(0));
        let late: Vec<String> = late.map(|note| note.frontmatter.id.clone()).collect();
        for id in &late {
            self.purge(at_ms, id, PurgeReason::Canary)?;
        }
        Ok(late)
    }
}

#[cfg(test)]
#[path = "quarantine_tests.rs"]
mod tests;
