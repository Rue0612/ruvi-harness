//! Anchored surgical edits (`docs/surgical-tools-design.md` §5).
//!
//! One edit replaces one region of a file's current text. Every region is
//! anchored on something the agent saw: the `sha256:` hash of a symbol's or
//! a line range's text as last read, or an exact string that occurs exactly
//! once. When the anchor no longer matches, the edit is refused
//! ([`EditError::Stale`], [`EditError::NotUnique`]) and the file is left as
//! it was, so an agent working from an old view re-reads instead of
//! overwriting someone else's change.
//!
//! The result carries the new text and an [`Excerpt`] of the lines the
//! replacement now occupies, whose hash anchors the next edit without a
//! re-read.

use super::lines_with_endings;
use super::read::{Excerpt, ReadError, excerpt, index, line_count, read_slice, read_symbol};
use crate::cartography::symbol::{FileSymbols, LineSpan, SymbolKind};
use crate::cartography::wire::MAX_BLOB_BYTES;
use crate::memory::anchor::TaggedHash;

/// Largest file an edit may produce: what the indexer still parses, so the
/// edited file keeps its symbols.
pub const MAX_EDITED_BYTES: usize = MAX_BLOB_BYTES as usize;

/// What an edit replaces.
#[derive(Clone, Copy, Debug)]
pub enum EditTarget<'a> {
    /// A whole symbol, whose text hashed to `expected` when last read.
    Symbol {
        /// The symbols indexed from the text being edited.
        symbols: &'a FileSymbols,
        /// Its file-local qualified name.
        qualname: &'a str,
        /// Its kind, when the name alone is ambiguous.
        kind: Option<SymbolKind>,
        /// Hash of its text as the agent last read it.
        expected: &'a TaggedHash,
    },
    /// Lines `start..=end`, whose text hashed to `expected`.
    Slice {
        /// First line, 1-based.
        start: u32,
        /// Last line; past the end means the last line.
        end: u32,
        /// Hash of those lines as the agent last read them.
        expected: &'a TaggedHash,
    },
    /// An exact string that must occur exactly once in the file.
    Text {
        /// The string to replace; not empty.
        old: &'a str,
    },
}

/// Why an edit was refused. The file is unchanged in every case.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    /// The region could not be found.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The region's text changed since the agent read it.
    #[error("the text changed since it was read; it now hashes to {current}")]
    Stale {
        /// The region's current hash.
        current: String,
    },
    /// The `old` string is empty.
    #[error("the text to replace must not be empty")]
    EmptyAnchor,
    /// The `old` string occurs this many times (0, or at least 2).
    #[error("the text to replace occurs {0} times; it must occur exactly once")]
    NotUnique(usize),
    /// The edited file would exceed [`MAX_EDITED_BYTES`].
    #[error("the edited file would exceed {MAX_EDITED_BYTES} bytes")]
    TooLarge,
}

/// An applied edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edited {
    /// The whole new file text.
    pub text: String,
    /// The lines the replacement now occupies, or `None` when the edit
    /// deleted whole lines.
    pub region: Option<Excerpt>,
}

/// Applies one anchored edit to `text`, the current content of `path`.
///
/// For a symbol or a line range, the replacement takes the place of whole
/// lines; if those ended with a line break and a non-empty replacement does
/// not, one is added, so the next line is never joined to it. An empty
/// replacement deletes the lines.
///
/// # Errors
///
/// An [`EditError`]; the text is then left unchanged.
pub fn apply_edit(
    path: &str,
    text: &str,
    target: EditTarget<'_>,
    replacement: &str,
) -> Result<Edited, EditError> {
    match target {
        EditTarget::Symbol {
            symbols,
            qualname,
            kind,
            expected,
        } => {
            let current = read_symbol(symbols, text, qualname, kind)?;
            replace_lines(path, text, &current, expected, replacement)
        }
        EditTarget::Slice {
            start,
            end,
            expected,
        } => {
            let current = read_slice(path, text, start, end)?;
            replace_lines(path, text, &current, expected, replacement)
        }
        EditTarget::Text { old } => replace_unique(path, text, old, replacement),
    }
}

fn replace_lines(
    path: &str,
    text: &str,
    current: &Excerpt,
    expected: &TaggedHash,
    replacement: &str,
) -> Result<Edited, EditError> {
    if !current.matches(expected) {
        return Err(EditError::Stale {
            current: current.hash.as_str().to_owned(),
        });
    }
    let lines = lines_with_endings(text);
    let before: usize = lines[..index(current.lines.start)]
        .iter()
        .map(|line| line.len())
        .sum();
    let after = before + current.text.len();
    let needs_break =
        !replacement.is_empty() && current.text.ends_with('\n') && !replacement.ends_with('\n');
    let mut new_text =
        String::with_capacity(text.len() - current.text.len() + replacement.len() + 1);
    new_text.push_str(&text[..before]);
    new_text.push_str(replacement);
    if needs_break {
        new_text.push('\n');
    }
    new_text.push_str(&text[after..]);
    if new_text.len() > MAX_EDITED_BYTES {
        return Err(EditError::TooLarge);
    }
    let inserted = replacement.len() + usize::from(needs_break);
    let region = region_of(path, &new_text, before, inserted);
    Ok(Edited {
        text: new_text,
        region,
    })
}

fn replace_unique(
    path: &str,
    text: &str,
    old: &str,
    replacement: &str,
) -> Result<Edited, EditError> {
    if old.is_empty() {
        return Err(EditError::EmptyAnchor);
    }
    let found = occurrences(text, old);
    let [at] = found[..] else {
        return Err(EditError::NotUnique(found.len()));
    };
    let mut new_text = String::with_capacity(text.len() - old.len() + replacement.len());
    new_text.push_str(&text[..at]);
    new_text.push_str(replacement);
    new_text.push_str(&text[at + old.len()..]);
    if new_text.len() > MAX_EDITED_BYTES {
        return Err(EditError::TooLarge);
    }
    // Report at least the line the edit happened on, even for a deletion.
    let region = region_of(path, &new_text, at, replacement.len().max(1));
    Ok(Edited {
        text: new_text,
        region,
    })
}

/// Start offsets of `needle` in `haystack`, overlapping ones included, up to
/// two: the caller only needs to know whether there is exactly one.
fn occurrences(haystack: &str, needle: &str) -> Vec<usize> {
    const ENOUGH_TO_REFUSE: usize = 2;
    let mut found = Vec::with_capacity(ENOUGH_TO_REFUSE);
    let mut from = 0;
    while found.len() < ENOUGH_TO_REFUSE {
        let Some(offset) = haystack[from..].find(needle) else {
            break;
        };
        let at = from + offset;
        found.push(at);
        from = at + haystack[at..].chars().next().map_or(1, char::len_utf8);
    }
    found
}

/// The whole lines of `text` that hold bytes `at..at + len`, or `None` when
/// that range is empty or past the end.
fn region_of(path: &str, text: &str, at: usize, len: usize) -> Option<Excerpt> {
    if len == 0 || at >= text.len() {
        return None;
    }
    let last_byte = (at + len).min(text.len()) - 1;
    let start = line_number(text, at);
    let end = line_number(text, last_byte);
    let lines = lines_with_endings(text);
    (end <= line_count(&lines)).then(|| excerpt(path, &lines, LineSpan { start, end }))
}

/// The 1-based line holding byte `offset`.
fn line_number(text: &str, offset: usize) -> u32 {
    let breaks = text.as_bytes()[..offset]
        .iter()
        .fold(0_usize, |count, &byte| count + usize::from(byte == b'\n'));
    u32::try_from(breaks + 1).unwrap_or(u32::MAX)
}
