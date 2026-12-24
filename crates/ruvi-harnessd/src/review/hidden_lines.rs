//! The lines of a change that bring in invisible characters
//! (`docs/walkthrough-design.md` §3). What makes an emoji does not count.

use std::collections::{BTreeSet, HashMap};

use crate::hidden_chars::is_hidden;

/// Joins two emoji into one.
const ZERO_WIDTH_JOINER: char = '\u{200d}';
/// Asks for the plain drawing of the symbol before it.
const TEXT_STYLE: char = '\u{fe0e}';
/// Asks for the emoji drawing of the symbol before it.
const EMOJI_STYLE: char = '\u{fe0f}';
/// Draws a key around the digit before it.
const KEYCAP: char = '\u{20e3}';
/// Letters that are also emoji.
const LETTER_EMOJI: &[char] = &['ℹ', 'Ⓜ', '🅰', '🅱', '🅾', '🅿'];
/// Where the emoji that join others are.
const JOINED_EMOJI: &[(char, char)] = &[
    ('\u{2194}', '\u{2195}'),
    ('\u{2600}', '\u{27bf}'),
    ('\u{2b00}', '\u{2bff}'),
    ('\u{1f000}', '\u{1faff}'),
];

/// A line with invisible characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HiddenLine {
    /// Its number, from 1.
    pub line: u32,
    /// Its invisible characters.
    pub chars: BTreeSet<char>,
}

/// The invisible characters of `text`, except the ones that make an emoji.
/// A tab does not count.
#[must_use]
pub fn hidden_chars(text: &str) -> BTreeSet<char> {
    let mut found = BTreeSet::new();
    let mut before = None;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\t' && is_hidden(ch) && !makes_an_emoji(before, ch, chars.peek().copied()) {
            found.insert(ch);
        }
        before = Some(ch);
    }
    found
}

/// The lines of `new` with invisible characters that `old` does not have.
#[must_use]
pub fn hidden_lines(old: &str, new: &str) -> Vec<HiddenLine> {
    let mut known: HashMap<&str, usize> = HashMap::new();
    for line in old
        .lines()
        .filter(|line| !line.is_ascii() || has_control(line))
    {
        *known.entry(line).or_default() += 1;
    }
    let mut found = Vec::new();
    for (line, number) in new.lines().zip(1u32..) {
        if line.is_ascii() && !has_control(line) {
            continue;
        }
        if let Some(left) = known.get_mut(line).filter(|left| **left > 0) {
            *left -= 1;
            continue;
        }
        let chars = hidden_chars(line);
        if !chars.is_empty() {
            found.push(HiddenLine {
                line: number,
                chars,
            });
        }
    }
    found
}

fn has_control(line: &str) -> bool {
    line.bytes().any(|b| b.is_ascii_control() && b != b'\t')
}

/// Whether the invisible `ch` is part of an emoji, between `before` and
/// `after`. Next to a letter it never is: there it would make two names
/// that look the same.
fn makes_an_emoji(before: Option<char>, ch: char, after: Option<char>) -> bool {
    let Some(before) = before else {
        return false;
    };
    match ch {
        ZERO_WIDTH_JOINER => (before == EMOJI_STYLE || joins(before)) && after.is_some_and(joins),
        EMOJI_STYLE if before.is_ascii() => after == Some(KEYCAP),
        TEXT_STYLE | EMOJI_STYLE => {
            LETTER_EMOJI.contains(&before)
                || !(before.is_ascii() || before.is_alphanumeric() || is_hidden(before))
        }
        _ => false,
    }
}

fn joins(ch: char) -> bool {
    JOINED_EMOJI
        .iter()
        .any(|&(first, last)| (first..=last).contains(&ch))
}

#[cfg(test)]
#[path = "hidden_lines_tests.rs"]
mod tests;
