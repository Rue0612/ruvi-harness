//! Cutting a large file into parts, so the parts parse on several threads
//! (`docs/cartography-design.md` §1).
//!
//! `syn` trees cannot cross threads, so each part is lexed, parsed and
//! indexed on its own thread from its own text. A part is either a run of
//! whole top-level items, or a run of members of one large `impl`, `trait`
//! or inline `mod`, parsed behind a copy of that item's header (everything
//! up to its `{`). Neither top-level items nor such members share anything
//! the indexer reads beyond that header, so the parts' results, joined in
//! order ([`crate::parts`]), are the whole file's.
//!
//! A cut the real lexer would not make (inside a literal, a comment, or an
//! item that goes on after a `}`) leaves a part that fails to lex or parse;
//! the file is then indexed in one piece, so a wrong cut costs time, never
//! a different answer.

use std::borrow::Cow;
use std::iter;
use std::ops::Range;

use crate::precheck::Outline;

/// Files smaller than this parse in one piece: below it, starting threads
/// costs about as much as it saves.
pub const PARALLEL_MIN_BYTES: usize = 16 * 1024;

/// Most threads a file is cut for, whatever the machine offers.
pub const MAX_PART_THREADS: usize = 8;

/// The closing brace a members part gets when the real one is in a later
/// part. The newline keeps it off the last member's line.
const SYNTHETIC_CLOSE: &str = "\n}";

/// One part of a file and how to read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartPlan {
    /// Whole top-level items: this range of the source.
    Items(Range<usize>),
    /// Members of one braced top-level item, read behind its header.
    Members {
        /// The item up to and including its `{`.
        header: Range<usize>,
        /// The members (in the last part, the real `}` too).
        members: Range<usize>,
        /// Whether these are the item's first members.
        first: bool,
        /// Whether these are its last, with its closing brace.
        last: bool,
    },
}

/// Precomputed newline counts for one [`PartPlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartLines {
    /// Newlines in `source` before the part's first line.
    pub lines_before: usize,
    /// For [`PartPlan::Members`], newlines between `header.end` and
    /// `members.start`. Zero for [`PartPlan::Items`].
    pub gap: usize,
}

impl PartPlan {
    /// The text the part's thread parses, and how many lines of the file
    /// come before that text's first line. A members part's text pads the
    /// gap between the header and the members with newlines, so every line
    /// in it shifts by the same amount.
    #[cfg(test)]
    #[must_use]
    pub fn text<'a>(&self, source: &'a str) -> (Cow<'a, str>, usize) {
        let lines = match self {
            Self::Items(range) => PartLines {
                lines_before: lines_before(source, range.start),
                gap: 0,
            },
            Self::Members {
                header, members, ..
            } => PartLines {
                lines_before: lines_before(source, header.start),
                gap: count_newlines(&source[header.end..members.start]),
            },
        };
        (self.text_with_lines(source, lines), lines.lines_before)
    }

    /// Materializes the part's text using newline counts precomputed by
    /// [`plan_lines`], avoiding rescanning from byte 0.
    #[must_use]
    pub fn text_with_lines<'a>(&self, source: &'a str, lines: PartLines) -> Cow<'a, str> {
        match self {
            Self::Items(range) => Cow::Borrowed(&source[range.clone()]),
            Self::Members {
                header,
                members,
                last,
                ..
            } => {
                let mut text = String::with_capacity(
                    header.len() + lines.gap + members.len() + SYNTHETIC_CLOSE.len(),
                );
                text.push_str(&source[header.clone()]);
                text.extend(iter::repeat_n('\n', lines.gap));
                text.push_str(&source[members.clone()]);
                if !last {
                    text.push_str(SYNTHETIC_CLOSE);
                }
                Cow::Owned(text)
            }
        }
    }
}

/// Computes [`PartLines`] for every plan in `plans` in a single forward pass
/// over `source`, scanning each byte at most once when `plans` are ordered.
#[must_use]
pub fn plan_lines(source: &str, plans: &[PartPlan]) -> Vec<PartLines> {
    let mut out = Vec::with_capacity(plans.len());
    let mut cursor = 0usize;
    let mut lines = 0usize;
    let mut cached_header: Option<(usize, usize, usize, usize)> = None;

    let mut lines_at = |offset: usize| -> usize {
        if offset >= cursor {
            lines += count_newlines(&source[cursor..offset]);
            cursor = offset;
            lines
        } else {
            count_newlines(&source[..offset])
        }
    };

    for part in plans {
        match part {
            PartPlan::Items(range) => {
                out.push(PartLines {
                    lines_before: lines_at(range.start),
                    gap: 0,
                });
            }
            PartPlan::Members {
                header, members, ..
            } => {
                let (header_start_lines, header_end_lines) = match cached_header {
                    Some((start, end, start_lines, end_lines))
                        if start == header.start && end == header.end =>
                    {
                        (start_lines, end_lines)
                    }
                    _ => {
                        let start_lines = lines_at(header.start);
                        let end_lines = lines_at(header.end);
                        cached_header = Some((header.start, header.end, start_lines, end_lines));
                        (start_lines, end_lines)
                    }
                };
                let members_start_lines = lines_at(members.start);
                out.push(PartLines {
                    lines_before: header_start_lines,
                    gap: members_start_lines.saturating_sub(header_end_lines),
                });
            }
        }
    }
    out
}

/// The parts of `source` for `threads` threads, in order and covering it.
/// One part means the file stays whole.
#[must_use]
pub fn plan(source: &str, outline: &Outline, threads: usize) -> Vec<PartPlan> {
    let len = source.len();
    if len < PARALLEL_MIN_BYTES || threads < 2 {
        return vec![PartPlan::Items(0..len)];
    }
    let target = len.div_ceil(threads);
    let bytes = source.as_bytes();
    let cuts = outline
        .ends
        .iter()
        .copied()
        .filter(|&end| end < len && starts_item(&bytes[end..]));
    let bounds: Vec<usize> = iter::once(0).chain(cuts).chain(iter::once(len)).collect();
    let mut plans = Vec::new();
    let mut run: Option<usize> = None;
    for pair in bounds.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if end - start > target
            && let Some(members) = member_plans(source, outline, start..end, target)
        {
            if let Some(run_start) = run.take() {
                plans.push(PartPlan::Items(run_start..start));
            }
            plans.extend(members);
            continue;
        }
        let run_start = *run.get_or_insert(start);
        if end - run_start >= target {
            plans.push(PartPlan::Items(run_start..end));
            run = None;
        }
    }
    if let Some(run_start) = run {
        plans.push(PartPlan::Items(run_start..len));
    }
    plans
}

/// Cuts the large top-level item in `item` between its members, or `None`
/// when it is not one braced item with members to cut between.
fn member_plans(
    source: &str,
    outline: &Outline,
    item: Range<usize>,
    target: usize,
) -> Option<Vec<PartPlan>> {
    let bytes = source.as_bytes();
    let close = last_before(&outline.ends, item.end + 1)?;
    let open = last_before(&outline.opens, close)?;
    let whole_item = open > item.start
        && bytes[close - 1] == b'}'
        && source[close..item.end].trim_ascii().is_empty()
        && opens_container(&bytes[item.start..open]);
    if !whole_item {
        return None;
    }
    let mut slices = Vec::new();
    let mut start = open;
    for &cut in &outline.member_ends {
        if cut > open && cut < close - 1 && cut - start >= target && starts_item(&bytes[cut..]) {
            slices.push(start..cut);
            start = cut;
        }
    }
    if slices.is_empty() {
        return None;
    }
    slices.push(start..item.end);
    let count = slices.len();
    Some(
        slices
            .into_iter()
            .enumerate()
            .map(|(index, members)| PartPlan::Members {
                header: item.start..open,
                members,
                first: index == 0,
                last: index + 1 == count,
            })
            .collect(),
    )
}

/// The last offset in sorted `offsets` that is below `limit`.
fn last_before(offsets: &[usize], limit: usize) -> Option<usize> {
    let count = offsets.partition_point(|&offset| offset < limit);
    count.checked_sub(1).map(|index| offsets[index])
}

/// Words that may come before a container's keyword.
const CONTAINER_PREFIXES: [&[u8]; 4] = [b"pub", b"unsafe", b"auto", b"default"];

/// Keywords of the items whose members are symbols of their own.
const CONTAINER_KEYWORDS: [&[u8]; 3] = [b"impl", b"trait", b"mod"];

/// Whether `header` (an item up to its `{`) reads as an `impl`, `trait` or
/// inline `mod`: outer attributes, comments and the [`CONTAINER_PREFIXES`]
/// skipped, the next word is one of [`CONTAINER_KEYWORDS`]. A function or
/// a macro body cut between statements would still parse, but would not
/// be joined, so such items are never cut. A wrong guess only costs the
/// whole-file fallback.
pub fn opens_container(mut header: &[u8]) -> bool {
    loop {
        header = header.trim_ascii_start();
        match header {
            [b'/', b'/', ..] => {
                let line_end = header.iter().position(|b| *b == b'\n');
                header = line_end.map_or(&[], |end| &header[end..]);
            }
            [b'/', b'*', ..] => match block_comment_len(header) {
                Some(len) => header = &header[len..],
                None => return false,
            },
            [b'#', b'[', ..] | [b'(', ..] => match group_len(header) {
                Some(len) => header = &header[len..],
                None => return false,
            },
            _ => {
                let word_len = header
                    .iter()
                    .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
                    .unwrap_or(header.len());
                let word = &header[..word_len];
                if CONTAINER_KEYWORDS.contains(&word) {
                    return true;
                }
                if word.is_empty() || !CONTAINER_PREFIXES.contains(&word) {
                    return false;
                }
                header = &header[word_len..];
            }
        }
    }
}

/// Length of the bracket group (`#[…]` or `(…)`) `rest` starts with, by
/// counting `(`, `[` and `)`, `]` alone, or `None` when it never closes.
fn group_len(rest: &[u8]) -> Option<usize> {
    let mut depth = 0usize;
    for (index, byte) in rest.iter().enumerate() {
        match byte {
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `rest` opens an outer item once whitespace and comments are
/// skipped: a word or an outer attribute. An inner attribute or doc
/// comment, which a part would accept at its start but the whole file
/// refuses there, or a `;` or `.` that goes on with the last item, is no
/// cut.
pub fn starts_item(mut rest: &[u8]) -> bool {
    loop {
        rest = rest.trim_ascii_start();
        match rest {
            [b'/', b'/' | b'*', b'!', ..] | [] => return false,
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
#[cfg(test)]
#[must_use]
pub fn lines_before(source: &str, offset: usize) -> usize {
    count_newlines(&source[..offset])
}

/// Counts ASCII newlines in `text`.
fn count_newlines(text: &str) -> usize {
    text.matches('\n').count()
}
