//! Anchored surgical edits (`docs/surgical-tools-design.md` §5).
//!
//! One edit replaces whole lines of a file's current text: one symbol or one
//! line range, anchored on the `sha256:` hash of exactly those bytes as the
//! agent last read them. When the hash no longer matches, the edit is
//! refused ([`EditError::Stale`]) and the file is left as it was, so an agent
//! working from an old view re-reads instead of overwriting someone else's
//! change. The replacement is written exactly as given or not at all: nothing
//! is added or adjusted on the agent's behalf.
//!
//! An exact-string anchor (`str_replace` style) is deliberately absent: a
//! short unique string proves nothing about the lines around it, while a
//! region hash proves the agent saw every byte it replaces (Rue, 2026-12-19:
//! always the safest option).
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
    /// The replaced lines end with a line break and the non-empty
    /// replacement does not, so the next line would be joined to it.
    #[error("the replacement must end with a line break, like the lines it replaces")]
    MissingLineBreak,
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
/// The replacement takes the place of whole lines. If those end with a line
/// break, a non-empty replacement must too ([`EditError::MissingLineBreak`]),
/// so the next line is never joined to it. An empty replacement deletes the
/// lines.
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
    if !replacement.is_empty() && current.text.ends_with('\n') && !replacement.ends_with('\n') {
        return Err(EditError::MissingLineBreak);
    }
    let mut new_text = String::with_capacity(text.len() - current.text.len() + replacement.len());
    new_text.push_str(&text[..before]);
    new_text.push_str(replacement);
    new_text.push_str(&text[after..]);
    if new_text.len() > MAX_EDITED_BYTES {
        return Err(EditError::TooLarge);
    }
    let region = region_of(path, &new_text, before, replacement.len());
    Ok(Edited {
        text: new_text,
        region,
    })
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
