//! What a project's memory tells from its own past, with no model: how
//! surprising a test's failure is, and which notes have faded
//! (`docs/memory-design.md` §5).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::memory::events::PurgeReason;
use crate::memory::provenance::Provenance;
use crate::memory::scoring::{
    Layer, Outcome, SURPRISE_FULL_BITS, SURPRISE_PROMOTE_BITS, SURPRISE_WINDOW, initial_strength,
    reinforce, should_prune, strength, surprise_bits,
};
use crate::memory::store::{Memory, MemoryError, StoredNote};

/// Active days after which a note nobody used is deleted, however strong it
/// began. The benchmark tunes it (§8).
pub const MAX_DORMANT_DAYS: usize = 90;
/// Milliseconds in a day.
pub(super) const DAY_MS: u64 = 24 * 60 * 60 * 1000;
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
    /// When each note was read, oldest first.
    reads: BTreeMap<String, Vec<u64>>,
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

    /// Counts that an agent read the note `id`, once for each day: more
    /// reads of one agent say nothing more of what the note is worth.
    pub(super) fn read(&mut self, id: &str, at_ms: u64) {
        self.active(at_ms);
        if !self.was_read(id, at_ms) {
            self.reads.entry(id.to_owned()).or_default().push(at_ms);
        }
    }

    /// Whether the note `id` was last read on the day of `at_ms`.
    pub(super) fn was_read(&self, id: &str, at_ms: u64) -> bool {
        let last = self.reads.get(id).and_then(|reads| reads.last());
        last.is_some_and(|last| last / DAY_MS == at_ms / DAY_MS)
    }

    /// The days with activity after that of `since_ms`.
    pub(super) fn active_days_after(&self, since_ms: u64) -> usize {
        self.days.range(since_ms / DAY_MS + 1..).count()
    }

    /// The days with activity after that of `since_ms`, up to that of
    /// `until_ms`.
    fn active_days_between(&self, since_ms: u64, until_ms: u64) -> usize {
        let (since, until) = (since_ms / DAY_MS, until_ms / DAY_MS);
        // A clock that went back is no time.
        if until <= since {
            return 0;
        }
        self.days.range(since + 1..=until).count()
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

    /// Whether the last run of the command `key` passed.
    #[must_use]
    pub fn last_run_passed(&self, key: &str) -> bool {
        let last = self.history.runs.get(key).and_then(VecDeque::back);
        last.is_some_and(|run| run.pass)
    }

    /// How strong `note` is now. It loses strength only on days with
    /// activity, so a vacation costs nothing, and gains some each time an
    /// agent reads it.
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
        // The code graph resolves too few links to tell what is important.
        let importance = 0.0;
        let faded = |from: f64, days: usize| {
            #[expect(clippy::cast_precision_loss, reason = "a count of days")]
            let days = days as f64;
            strength(from, importance, days, layer)
        };
        let mut now = initial_strength(bits.min(SURPRISE_FULL_BITS));
        let mut since = note.created_at_ms;
        for &read in self.reads_of(note) {
            now = reinforce(faded(now, self.history.active_days_between(since, read)));
            since = read;
        }
        faded(now, self.history.active_days_after(since))
    }

    fn last_use(&self, note: &StoredNote) -> u64 {
        let last = self.reads_of(note).last();
        last.copied().unwrap_or(note.created_at_ms)
    }

    fn reads_of(&self, note: &StoredNote) -> &[u64] {
        let reads = self.history.reads.get(&note.frontmatter.id);
        reads.map_or(&[], Vec::as_slice)
    }

    /// Deletes the notes that faded, never the user's own, and returns their
    /// ids. A quarantined one waits for an answer instead.
    ///
    /// # Errors
    /// A note can't be deleted. Those before it are.
    pub fn forget_faded(&mut self, at_ms: u64) -> Result<Vec<String>, MemoryError> {
        let faded: Vec<String> = self
            .notes()
            .filter(|note| !matches!(note.frontmatter.provenance, Provenance::User {}))
            .filter(|note| !note.status.quarantined)
            .filter(|note| {
                should_prune(self.strength(note))
                    || self.history.active_days_after(self.last_use(note)) > MAX_DORMANT_DAYS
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
