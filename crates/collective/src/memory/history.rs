//! What a project's memory tells from its own past, with no model: how
//! surprising a test's failure is, and which notes have faded
//! (`docs/memory-design.md` §5).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::memory::events::PurgeReason;
use crate::memory::provenance::Provenance;
use crate::memory::scoring::{
    Layer, Outcome, SURPRISE_FULL_BITS, SURPRISE_PROMOTE_BITS, SURPRISE_WINDOW, initial_strength,
    should_prune, strength, surprise_bits,
};
use crate::memory::store::{Memory, MemoryError, StoredNote};

/// Active days after which a note nobody used is deleted, however strong it
/// began. The benchmark tunes it (§8).
pub const MAX_DORMANT_DAYS: usize = 90;
/// Milliseconds in a day.
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// Thousandths of a bit in a bit.
const MILLIBITS: f64 = 1000.0;

/// How one run of a command ended.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Run {
    pass: bool,
    /// Hashes of the tests that failed. A run that failed without them says
    /// nothing of any one test.
    failed: BTreeSet<String>,
}

/// The last runs of each command, and the days with activity.
#[derive(Debug, Default)]
pub(super) struct History {
    runs: BTreeMap<String, VecDeque<Run>>,
    days: BTreeSet<u64>,
}

impl History {
    /// Counts the day of an event.
    pub(super) fn active(&mut self, at_ms: u64) {
        self.days.insert(at_ms / DAY_MS);
    }

    /// Counts a run of the command `key`.
    pub(super) fn ran(&mut self, key: &str, pass: bool, failed: &[String]) {
        let runs = self.runs.entry(key.to_owned()).or_default();
        if runs.len() == SURPRISE_WINDOW {
            runs.pop_front();
        }
        runs.push_back(Run {
            pass,
            failed: failed.iter().cloned().collect(),
        });
    }

    /// The days with activity after that of `since_ms`.
    fn active_days_after(&self, since_ms: u64) -> usize {
        self.days.range(since_ms / DAY_MS + 1..).count()
    }
}

/// `bits` as the log keeps them.
#[must_use]
pub fn millibits(bits: f64) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the range of u32, and a NaN becomes 0"
    )]
    let whole = (bits * MILLIBITS).round().clamp(0.0, f64::from(u32::MAX)) as u32;
    whole
}

impl Memory {
    /// How surprising it is, in bits, that the test hashed as `test` fails in
    /// a run of the command `key`, going by the runs so far.
    #[must_use]
    pub fn surprise_of_failure(&self, key: &str, test: &str) -> f64 {
        let runs = self.history.runs.get(key).into_iter().flatten();
        let past: Vec<Outcome> = runs
            .filter(|run| run.pass || !run.failed.is_empty())
            .map(|run| {
                if run.failed.contains(test) {
                    Outcome::Fail
                } else {
                    Outcome::Pass
                }
            })
            .collect();
        surprise_bits(&past, Outcome::Fail)
    }

    /// How strong `note` is now. It loses strength only on days with
    /// activity, so a vacation costs nothing.
    #[must_use]
    pub fn strength(&self, note: &StoredNote) -> f64 {
        // Without an observation it starts as one that just passes.
        let bits = note.evidence.map_or(SURPRISE_PROMOTE_BITS, |evidence| {
            f64::from(evidence.millibits) / MILLIBITS
        });
        let layer = if note.status.promoted {
            Layer::Long
        } else {
            Layer::Short
        };
        let days = self.history.active_days_after(note.created_at_ms);
        // Uses and distance in the code graph count from when notes are served.
        let importance = 0.0;
        #[expect(clippy::cast_precision_loss, reason = "a count of days")]
        let days = days as f64;
        strength(
            initial_strength(bits.min(SURPRISE_FULL_BITS)),
            importance,
            days,
            layer,
        )
    }

    /// Deletes the notes that faded, never the user's own, and returns their
    /// ids.
    ///
    /// # Errors
    /// A note can't be deleted. Those before it are.
    pub fn forget_faded(&mut self, at_ms: u64) -> Result<Vec<String>, MemoryError> {
        let faded: Vec<String> = self
            .notes()
            .filter(|note| !matches!(note.frontmatter.provenance, Provenance::User {}))
            .filter(|note| {
                should_prune(self.strength(note))
                    || self.history.active_days_after(note.created_at_ms) > MAX_DORMANT_DAYS
            })
            .map(|note| note.frontmatter.id.clone())
            .collect();
        for id in &faded {
            self.purge(at_ms, id, PurgeReason::Decayed)?;
        }
        Ok(faded)
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
