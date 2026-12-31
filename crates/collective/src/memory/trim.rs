//! Keeps the event log from growing without an end (decision `0142`).
//!
//! Only results of commands go. What happened to a note always stays, and so
//! does one event of each day, because notes fade by days with activity
//! (`docs/memory-design.md` §5).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use crate::memory::events::{Event, EventKind, EventLogError, segments};
use crate::memory::history::DAY_MS;
use crate::memory::scoring::SURPRISE_WINDOW;
use crate::private_fs::private_options;

/// Extension of a segment that is being written again. No reader takes it.
const NEW_EXT: &str = "new";

/// How many bytes the log in `dir` has.
pub(super) fn size(dir: &Path) -> io::Result<u64> {
    let sizes = segments(dir)?.into_iter().map(fs::metadata);
    sizes.map(|meta| meta.map(|meta| meta.len())).sum()
}

/// Drops the results that no surprise is computed from any more, and then
/// the oldest ones, until all of them take at most `results` bytes. Nothing
/// may be writing to a segment.
///
/// Each segment is replaced whole, so a crash leaves a log that lost some of
/// them, and never a damaged one.
pub(super) fn trim(dir: &Path, results: u64) -> Result<(), EventLogError> {
    let mut kept = Kept {
        left: results,
        runs: BTreeMap::new(),
        days: BTreeSet::new(),
    };
    for path in segments(dir)?.iter().rev() {
        let bytes = fs::read(path)?;
        let mut lines: Vec<&[u8]> = Vec::new();
        let all: Vec<&[u8]> = bytes.split_inclusive(|b| *b == b'\n').collect();
        for (at, line) in all.into_iter().enumerate().rev() {
            let event = serde_json::from_slice(line).map_err(|err| EventLogError::Corrupt {
                file: path.clone(),
                line: at + 1,
                reason: err.to_string(),
            })?;
            if kept.keeps(event, line.len() as u64) {
                lines.push(line);
            }
        }
        lines.reverse();
        replace(path, &lines.concat(), bytes.len())?;
    }
    File::open(dir)?.sync_all()?;
    Ok(())
}

/// Puts `new` in place of the segment at `path`, which has `old` bytes.
fn replace(path: &Path, new: &[u8], old: usize) -> io::Result<()> {
    if new.len() == old {
        return Ok(());
    }
    if new.is_empty() {
        return fs::remove_file(path);
    }
    let temporary = path.with_extension(NEW_EXT);
    let mut options = private_options();
    let mut file = options
        .write(true)
        .create(true)
        .truncate(true)
        .open(&temporary)?;
    file.write_all(new)?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

/// What stays, going from the newest event to the oldest.
struct Kept {
    /// How many bytes of results still fit.
    left: u64,
    /// How many results of each command stay.
    runs: BTreeMap<String, usize>,
    days: BTreeSet<u64>,
}

impl Kept {
    /// Whether `event`, a line of `len` bytes, stays.
    fn keeps(&mut self, event: Event, len: u64) -> bool {
        // The newest event is always the first of its day, so the log never
        // forgets its last number.
        let is_first = self.days.insert(event.at_ms / DAY_MS);
        let EventKind::Observation { key, .. } = event.kind else {
            return true;
        };
        if len > self.left {
            return is_first;
        }
        let runs = self.runs.entry(key).or_default();
        if *runs == SURPRISE_WINDOW {
            return is_first;
        }
        *runs += 1;
        self.left -= len;
        true
    }
}

#[cfg(test)]
#[path = "trim_tests.rs"]
mod tests;
