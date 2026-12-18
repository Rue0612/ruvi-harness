//! Bounded in-memory store of full command outputs behind compact results
//! (`output_read`, `docs/memory-design.md` §6–7, `docs/command-shims-design.md`
//! §4 step 1).
//!
//! A harness tool shows the agent a compact rendering and keeps the full text
//! here under a handle; the agent reads it back with `output_read` only when
//! it needs more. The store never touches the disk: outputs can hold secrets
//! the agent printed, and they are only useful during the session.
//!
//! One store serves one agent. The daemon picks the store from the socket a
//! request arrives on, so a handle names an output only within that agent's
//! own store. Handles are therefore sequential (`out-1`, `out-2`, …), which
//! also keeps them byte-stable across identical runs.

use std::collections::VecDeque;

/// Most outputs kept per store; the oldest is dropped first.
pub const MAX_OUTPUTS: usize = 64;
/// Most bytes kept per store, summed over outputs; the oldest go first.
pub const MAX_STORE_BYTES: usize = 16 * 1024 * 1024;
/// Most bytes kept of one output; the rest is cut and the cut is recorded.
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// Most lines returned by one read.
pub const MAX_READ_LINES: usize = 200;
/// Most bytes returned by one read.
pub const MAX_READ_BYTES: usize = 64 * 1024;
/// Prefix of every handle.
pub const HANDLE_PREFIX: &str = "out-";

/// Why a read failed. The messages are fixed, so no agent text is echoed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// The handle was never issued by this store.
    #[error("unknown output handle")]
    Unknown,
    /// The output was dropped to stay within the store's bounds.
    #[error("this output was dropped to save memory; run the command again")]
    Expired,
}

/// Which lines to read: 1-based `offset`, at most `limit` lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineRange {
    /// First line, 1-based.
    pub offset: usize,
    /// Most lines to return (capped at [`MAX_READ_LINES`]).
    pub limit: usize,
}

impl Default for LineRange {
    fn default() -> Self {
        Self {
            offset: 1,
            limit: MAX_READ_LINES,
        }
    }
}

/// Part of a stored output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputSlice {
    /// The lines, joined with `\n`.
    pub text: String,
    /// First line returned (1-based); `0` when no line was returned.
    pub first_line: usize,
    /// Last line returned (1-based); `0` when no line was returned.
    pub last_line: usize,
    /// Lines in the stored output.
    pub total_lines: usize,
    /// Bytes of the original output that were cut before storing.
    pub cut_bytes: usize,
}

#[derive(Debug)]
struct Entry {
    seq: u64,
    text: String,
    cut_bytes: usize,
}

/// One agent's outputs, bounded by [`MAX_OUTPUTS`] and [`MAX_STORE_BYTES`].
#[derive(Debug, Default)]
pub struct OutputStore {
    entries: VecDeque<Entry>,
    bytes: usize,
    last_seq: u64,
}

impl OutputStore {
    /// Stores `text` and returns its handle. Text past [`MAX_OUTPUT_BYTES`]
    /// is cut on a character boundary; older outputs are dropped as needed.
    pub fn insert(&mut self, text: &str) -> String {
        let kept = prefix_within(text, MAX_OUTPUT_BYTES);
        self.last_seq += 1;
        let entry = Entry {
            seq: self.last_seq,
            text: kept.to_owned(),
            cut_bytes: text.len() - kept.len(),
        };
        while self.entries.len() >= MAX_OUTPUTS
            || (!self.entries.is_empty() && self.bytes + entry.text.len() > MAX_STORE_BYTES)
        {
            if let Some(old) = self.entries.pop_front() {
                self.bytes -= old.text.len();
            }
        }
        self.bytes += entry.text.len();
        self.entries.push_back(entry);
        format!("{HANDLE_PREFIX}{}", self.last_seq)
    }

    /// Reads `range` of the output behind `handle`, within
    /// [`MAX_READ_LINES`] and [`MAX_READ_BYTES`].
    pub fn read(&self, handle: &str, range: LineRange) -> Result<OutputSlice, ReadError> {
        let seq = parse_handle(handle).ok_or(ReadError::Unknown)?;
        if seq == 0 || seq > self.last_seq {
            return Err(ReadError::Unknown);
        }
        let entry = self
            .entries
            .iter()
            .find(|e| e.seq == seq)
            .ok_or(ReadError::Expired)?;
        Ok(slice(entry, range))
    }

    /// Bytes currently held.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Outputs currently held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the store holds no output.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn parse_handle(handle: &str) -> Option<u64> {
    let digits = handle.strip_prefix(HANDLE_PREFIX)?;
    // Only canonical decimal: no sign, no leading zero, so one output has
    // exactly one handle.
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn slice(entry: &Entry, range: LineRange) -> OutputSlice {
    let total_lines = entry.text.lines().count();
    let first = range.offset.max(1);
    let limit = range.limit.min(MAX_READ_LINES);
    let mut text = String::new();
    let mut last_line = 0;
    for (index, line) in entry.text.lines().enumerate().skip(first - 1).take(limit) {
        let extra = usize::from(!text.is_empty()) + line.len();
        if text.len() + extra > MAX_READ_BYTES {
            if text.is_empty() {
                // One line longer than a whole read: return its start, so
                // the read still makes progress.
                text.push_str(prefix_within(line, MAX_READ_BYTES));
                last_line = index + 1;
            }
            break;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
        last_line = index + 1;
    }
    OutputSlice {
        text,
        first_line: if last_line == 0 { 0 } else { first },
        last_line,
        total_lines,
        cut_bytes: entry.cut_bytes,
    }
}

/// The longest prefix of `text` of at most `max` bytes, on a char boundary.
fn prefix_within(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
#[path = "outputs_tests.rs"]
mod tests;
