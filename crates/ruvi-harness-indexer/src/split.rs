//! Cutting a large file into parts at top-level item boundaries, so the
//! parts parse on several threads (`docs/cartography-design.md` §1).
//!
//! `syn` trees cannot cross threads, so each part is lexed, parsed and
//! indexed on its own thread from its slice of the source. Top-level items
//! share nothing the indexer reads (no scope, no module path), so the
//! parts' results, joined in order with their lines and symbol indexes
//! shifted, are the whole file's. A cut the real lexer would not make
//! (inside a literal, a comment, or an item that goes on after a `}`)
//! leaves a part that fails to lex or parse; the caller then indexes the
//! whole file in one piece, so a wrong cut costs time, never a different
//! answer.

use std::ops::Range;

/// Files smaller than this parse in one piece: below it, starting threads
/// costs about as much as it saves.
pub const PARALLEL_MIN_BYTES: usize = 16 * 1024;

/// Most parts a file is cut into, whatever the machine offers.
pub const MAX_PARTS: usize = 8;

/// Byte ranges of at most `parts` contiguous parts covering `source`, cut
/// at offsets from `ends` (sorted, as [`crate::precheck::top_level_ends`]
/// returns them) where a new item plainly starts. One range means the file
/// stays whole.
#[must_use]
pub fn plan(source: &str, ends: &[usize], parts: usize) -> Vec<Range<usize>> {
    let len = source.len();
    let bytes = source.as_bytes();
    let target = len / parts.max(1);
    let mut ranges = Vec::new();
    let mut start = 0;
    let mut cuts = ends
        .iter()
        .copied()
        .filter(|&end| end < len && starts_item(&bytes[end..]));
    while ranges.len() + 1 < parts {
        let goal = start + target;
        let Some(cut) = cuts.by_ref().find(|&end| end >= goal) else {
            break;
        };
        ranges.push(start..cut);
        start = cut;
    }
    ranges.push(start..len);
    ranges
}

/// Whether `rest` opens an outer item once whitespace and comments are
/// skipped: a word or an outer attribute. An inner attribute or doc
/// comment, which a part would accept at its start but the whole file
/// refuses there, or a `;` or `.` that goes on with the last item, is no
/// cut.
fn starts_item(mut rest: &[u8]) -> bool {
    loop {
        rest = rest.trim_ascii_start();
        match rest {
            [b'/', b'/' | b'*', b'!', ..] => return false,
            [b'/', b'/', ..] => {
                let line_end = rest.iter().position(|b| *b == b'\n');
                rest = line_end.map_or(&[], |end| &rest[end..]);
            }
            [b'/', b'*', ..] => match block_comment_len(rest) {
                Some(len) => rest = &rest[len..],
                None => return false,
            },
            [b'#', b'[', ..] => return true,
            [first, ..] => return first.is_ascii_alphabetic() || *first == b'_',
            [] => return false,
        }
    }
}

/// Length of the (possibly nested) block comment `rest` starts with, or
/// `None` when it never closes.
fn block_comment_len(rest: &[u8]) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0;
    while pos + 1 < rest.len() {
        match (rest[pos], rest[pos + 1]) {
            (b'/', b'*') => {
                depth += 1;
                pos += 2;
            }
            (b'*', b'/') => {
                depth -= 1;
                pos += 2;
                if depth == 0 {
                    return Some(pos);
                }
            }
            _ => pos += 1,
        }
    }
    None
}

/// Number of `\n` before `offset`: what turns a part's 1-based line into
/// the file's.
#[must_use]
pub fn lines_before(source: &str, offset: usize) -> usize {
    source.as_bytes()[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
}
