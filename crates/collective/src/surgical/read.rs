//! `read_symbol` and `read_slice`: the exact text of one symbol or one line
//! range, with its `sha256:` hash and where it is
//! (`docs/surgical-tools-design.md` §3).
//!
//! The symbols must have been indexed from the same `text` the read gets;
//! a span past the end of `text` means they were not, and the read fails
//! closed with [`ReadError::StaleIndex`] instead of guessing.

use std::fmt::Write as _;

use super::{lines_with_endings, text_hash};
use crate::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use crate::memory::anchor::TaggedHash;

/// Most lines one read returns. A longer symbol is refused with its span,
/// so the agent reads the part it needs with `read_slice`.
pub const MAX_READ_LINES: u32 = 400;

/// Keyword that starts the header of a returned excerpt.
pub const TEXT_KEYWORD: &str = "TEXT";

/// Keyword that starts the answer for content the agent already holds.
pub const UNCHANGED_KEYWORD: &str = "UNCHANGED";

/// Why a read failed. The messages are fixed, so no file text is echoed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// No symbol with that name (and kind, when given) in the file.
    #[error("no such symbol in this file")]
    NotFound,
    /// Several symbols match; none is picked. Giving the kind may settle it.
    #[error("{0} symbols match; give the kind or read a line range")]
    Ambiguous(usize),
    /// The range starts at 0, ends before it starts, or starts past the
    /// end of the file.
    #[error("line range {start}-{end} is outside the file's {lines} lines")]
    OutOfRange {
        /// Requested first line.
        start: u32,
        /// Requested last line.
        end: u32,
        /// Lines in the file.
        lines: u32,
    },
    /// More than [`MAX_READ_LINES`] lines were asked for.
    #[error(
        "lines {start}-{end} exceed the {MAX_READ_LINES}-line read limit; read a smaller range"
    )]
    TooLong {
        /// First line of the request.
        start: u32,
        /// Last line of the request.
        end: u32,
    },
    /// The symbol's span does not fit the text: the index is of other bytes.
    #[error("the symbol index does not match this file's current text")]
    StaleIndex,
}

/// Exact text taken from one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    /// Repository path of the file.
    pub path: String,
    /// Where the text is, 1-based and inclusive.
    pub lines: LineSpan,
    /// The lines, byte for byte, line endings included.
    pub text: String,
    /// [`text_hash`] of `text`.
    pub hash: TaggedHash,
}

impl Excerpt {
    /// The excerpt as the agent sees it: a one-line header
    /// (`TEXT <path> L<start>-<end> <hash>`), then the text.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(self.text.len() + self.path.len() + HEADER_SLACK);
        push_header(&mut out, TEXT_KEYWORD, &self.path, self.lines, &self.hash);
        out.push_str(&self.text);
        out
    }

    /// The one-line answer that replaces this excerpt when the agent
    /// already holds it: `UNCHANGED <path> L<start>-<end> <hash>`.
    #[must_use]
    pub fn render_unchanged(&self) -> String {
        let mut out = String::with_capacity(self.path.len() + HEADER_SLACK);
        push_header(
            &mut out,
            UNCHANGED_KEYWORD,
            &self.path,
            self.lines,
            &self.hash,
        );
        out
    }

    /// Whether `known` is this excerpt's hash, so a caller that already has
    /// the text can be answered with [`Self::render_unchanged`].
    ///
    /// The skip happens only when the agent itself presents the hash: the
    /// harness never decides on its own that the agent still holds a text
    /// (`docs/surgical-tools-design.md` §4).
    #[must_use]
    pub fn matches(&self, known: &TaggedHash) -> bool {
        self.hash == *known
    }
}

/// Room for the header's keyword, line numbers and hash.
const HEADER_SLACK: usize = 128;

fn push_header(out: &mut String, keyword: &str, path: &str, lines: LineSpan, hash: &TaggedHash) {
    let _ = write!(out, "{keyword} ");
    push_display_path(out, path);
    let _ = writeln!(out, " L{}-{} {}", lines.start, lines.end, hash.as_str());
}

/// Appends `path` with control characters and spaces replaced, so a
/// hostile file name can neither break the header line nor shift its fields.
pub(crate) fn push_display_path(out: &mut String, path: &str) {
    out.extend(path.chars().map(|c| {
        if c.is_control() || c.is_whitespace() {
            PATH_REPLACEMENT
        } else {
            c
        }
    }));
}

/// Stands in for a control or space character of a path in a header.
const PATH_REPLACEMENT: char = '?';

/// Reads lines `start..=end` of `text`. An `end` past the last line is cut
/// to it, so "the rest of the file" needs no line count.
///
/// # Errors
///
/// [`ReadError::OutOfRange`] or [`ReadError::TooLong`].
pub fn read_slice(path: &str, text: &str, start: u32, end: u32) -> Result<Excerpt, ReadError> {
    let lines = lines_with_endings(text);
    let total = line_count(&lines);
    if start == 0 || end < start || start > total {
        return Err(ReadError::OutOfRange {
            start,
            end,
            lines: total,
        });
    }
    let end = end.min(total);
    if end - start >= MAX_READ_LINES {
        return Err(ReadError::TooLong { start, end });
    }
    Ok(excerpt(path, &lines, LineSpan { start, end }))
}

/// Reads the symbol named `qualname` (of `kind`, when given) from `text`,
/// whose symbols are `symbols`.
///
/// # Errors
///
/// [`ReadError::NotFound`], [`ReadError::Ambiguous`],
/// [`ReadError::TooLong`] or [`ReadError::StaleIndex`].
pub fn read_symbol(
    symbols: &FileSymbols,
    text: &str,
    qualname: &str,
    kind: Option<SymbolKind>,
) -> Result<Excerpt, ReadError> {
    let symbol = find_symbol(symbols, qualname, kind)?;
    let span = symbol.lines;
    if span.end - span.start >= MAX_READ_LINES {
        return Err(ReadError::TooLong {
            start: span.start,
            end: span.end,
        });
    }
    let lines = lines_with_endings(text);
    if span.end > line_count(&lines) {
        return Err(ReadError::StaleIndex);
    }
    Ok(excerpt(symbols.path(), &lines, span))
}

/// The one symbol named `qualname`, of `kind` when given.
///
/// # Errors
///
/// [`ReadError::NotFound`] or [`ReadError::Ambiguous`]: two symbols with one
/// identity are never told apart by position (fail closed, as for anchors).
pub fn find_symbol<'a>(
    symbols: &'a FileSymbols,
    qualname: &str,
    kind: Option<SymbolKind>,
) -> Result<&'a SymbolRecord, ReadError> {
    let mut matches = symbols.symbols().iter().filter(|symbol| {
        symbol.qualname == qualname && kind.is_none_or(|kind| symbol.kind == kind)
    });
    let first = matches.next().ok_or(ReadError::NotFound)?;
    let others = matches.count();
    if others == 0 {
        Ok(first)
    } else {
        Err(ReadError::Ambiguous(others + 1))
    }
}

/// Lines in a split text, saturating at `u32::MAX` (files that large are
/// refused long before this, by the indexer's blob cap).
pub(crate) fn line_count(lines: &[&str]) -> u32 {
    u32::try_from(lines.len()).unwrap_or(u32::MAX)
}

/// The excerpt of `span`, already checked to lie within `lines`.
pub(crate) fn excerpt(path: &str, lines: &[&str], span: LineSpan) -> Excerpt {
    let first = index(span.start);
    let text: String = lines[first..=index(span.end)].concat();
    let hash = text_hash(&text);
    Excerpt {
        path: path.to_owned(),
        lines: span,
        text,
        hash,
    }
}

/// The 0-based index of a 1-based line number already checked in range.
pub(crate) fn index(line: u32) -> usize {
    usize::try_from(line - 1).unwrap_or(usize::MAX)
}
