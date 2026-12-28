//! Reads a worktree's `.env` file (ADR 0062).
//!
//! Loaders disagree on the details of the format. Where they do, every reading
//! counts; a line that can't be read with certainty refuses the whole file.
//! Error messages name lines, never what is in them.

use std::collections::BTreeSet;
use std::io;

use crate::canary::is_sensitive_env_key;
use crate::zone_specs::WORKTREE_DOT_ENV;

/// Minimum length of a value the secret check looks for, to avoid false
/// positives on trivial values like `0` or `false`.
pub(crate) const MIN_WATCHED_LEN: usize = 6;
/// Characters that end a line: some loaders also take a lone `\r`.
const LINE_ENDS: [char; 2] = ['\r', '\n'];
/// How many of an unquoted value's readings, the first ones, leave out a
/// comment after a space.
const READINGS_WITHOUT_COMMENT: usize = 2;
/// Characters that open and close a quoted value.
pub(crate) const QUOTES: [char; 3] = ['"', '\'', '`'];

const NOT_AN_ASSIGNMENT: &str =
    "is not a KEY=value line. A value with several lines needs quotes around it";
const NEVER_CLOSED: &str = "opens a quote that is never closed";
const TEXT_AFTER_QUOTE: &str = "has text after the closing quote";
const UNCLEAR_BACKSLASH: &str =
    "has a backslash that programs read in different ways. Put the value in double quotes";
const KEY_INSIDE_VALUE: &str =
    "sets a sensitive key inside a quoted value: a closing quote may be missing above it";

/// One piece of a `.env` file, in file order.
#[derive(Debug)]
pub(crate) enum EnvEntry<'a> {
    /// A comment or a blank line, with its line end.
    Other(&'a str),
    /// A `KEY=value` assignment.
    Assignment(EnvAssignment<'a>),
}

/// A `KEY=value` assignment, over as many lines as its value has.
#[derive(Debug)]
pub(crate) struct EnvAssignment<'a> {
    /// The whole assignment as written, with its comment and line end.
    pub(crate) source: &'a str,
    /// The indent and `export `, as written.
    pub(crate) prefix: &'a str,
    /// The variable's name.
    pub(crate) key: &'a str,
    /// The comment after the value, with its `#`; empty without one.
    pub(crate) comment: &'a str,
    /// What loaders may take as the value, shortest first; never empty.
    readings: Vec<&'a str>,
    /// Whether the value was written between quotes.
    quoted: bool,
}

impl EnvAssignment<'_> {
    /// Whether every loader reads an empty value.
    pub(crate) fn is_empty(&self) -> bool {
        self.readings.iter().all(|reading| reading.is_empty())
    }

    /// The values that loaders which know comments take from it, with their
    /// escapes decoded.
    pub(crate) fn values(&self) -> impl Iterator<Item = String> {
        self.readings
            .iter()
            .take(READINGS_WITHOUT_COMMENT)
            .map(|text| unescape(text))
    }

    /// The shortest value a loader may take from it, with its escapes decoded
    /// and, for an unquoted value, without quotes; `None` when all are empty.
    /// A comment after an empty value doesn't count.
    pub(crate) fn shortest_value(&self) -> Option<String> {
        let is_comment = |text: &str| {
            !self.quoted && text.starts_with('#') && text.contains(char::is_whitespace)
        };
        let value = self
            .readings
            .iter()
            .find(|text| !text.is_empty() && !is_comment(text))?;
        let decoded = unescape(value);
        Some(if self.quoted {
            decoded
        } else {
            decoded.replace(QUOTES, "")
        })
    }

    /// The texts that give the value away: as written, with its backslash
    /// escapes decoded and, for an unquoted value, without the quotes that a
    /// shell removes. Empty for a value that is too short.
    pub(crate) fn watched_texts(&self) -> BTreeSet<String> {
        let decoded: Vec<String> = self.readings.iter().map(|text| unescape(text)).collect();
        let mut texts = shortest_watched(self.readings.iter().copied());
        texts.extend(shortest_watched(decoded.iter().map(String::as_str)));
        if !self.quoted {
            let joined: Vec<String> = decoded
                .iter()
                .map(|text| text.replace(QUOTES, ""))
                .collect();
            texts.extend(shortest_watched(joined.iter().map(String::as_str)));
        }
        texts
    }
}

/// The texts of the first reading long enough to have any: the longer readings
/// contain it.
fn shortest_watched<'a>(readings: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    readings
        .map(watched_lines)
        .find(|texts| !texts.is_empty())
        .unwrap_or_default()
}

/// Each line of `value` on its own, so that a part of the value is recognized
/// too; the whole value when all of its lines are short.
pub(crate) fn watched_lines(value: &str) -> BTreeSet<String> {
    let lines: BTreeSet<String> = value
        .split(LINE_ENDS)
        .map(str::trim)
        .filter(|line| line.len() >= MIN_WATCHED_LEN && !is_pem_frame(line))
        .map(str::to_owned)
        .collect();
    if lines.is_empty() && value.len() >= MIN_WATCHED_LEN {
        return BTreeSet::from([value.to_owned()]);
    }
    lines
}

/// The first or last line of a PEM block, the same in every file of its kind.
fn is_pem_frame(line: &str) -> bool {
    (line.starts_with("-----BEGIN ") || line.starts_with("-----END ")) && line.ends_with("-----")
}

/// Decodes the backslash escapes of a double-quoted value.
pub(crate) fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Splits a `.env` file into its entries, which together hold all of `text`.
///
/// # Errors
///
/// `InvalidData` naming the first line that can't be read with certainty.
pub(crate) fn parse_env_file(text: &str) -> io::Result<Vec<EnvEntry<'_>>> {
    let mut entries = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let line = &text[start..line_end(text, start)];
        let content = skip_indent(line);
        let (entry, end) = if content.is_empty() || content.starts_with('#') {
            let end = next_line(text, start);
            (EnvEntry::Other(&text[start..end]), end)
        } else {
            let (assignment, end) = parse_assignment(text, start, line)?;
            (EnvEntry::Assignment(assignment), end)
        };
        entries.push(entry);
        start = end;
    }
    Ok(entries)
}

/// The assignment whose first line, `line`, is at `start`, and where the next
/// entry starts.
fn parse_assignment<'a>(
    text: &'a str,
    start: usize,
    line: &'a str,
) -> io::Result<(EnvAssignment<'a>, usize)> {
    let (prefix, key, raw) =
        split_assignment(line).ok_or_else(|| refused(text, start, NOT_AN_ASSIGNMENT))?;
    let raw_start = start + line.len() - raw.len();
    let quote = raw.chars().next().filter(|first| QUOTES.contains(first));
    let (readings, comment, last) = if let Some(quote) = quote {
        let (value, after) = quoted_value(text, raw_start, quote)?;
        (vec![value], &text[after..line_end(text, after)], after)
    } else {
        let (readings, comment) = unquoted_readings(text, start, raw.trim_end())?;
        (readings, comment, raw_start)
    };
    let end = next_line(text, last);
    let assignment = EnvAssignment {
        source: &text[start..end],
        prefix,
        key,
        comment,
        readings,
        quoted: quote.is_some(),
    };
    Ok((assignment, end))
}

/// The indent with `export `, the key and the raw value, without the spaces
/// before it; `None` for any other line.
fn split_assignment(line: &str) -> Option<(&str, &str, &str)> {
    let content = skip_indent(line);
    let named = content
        .strip_prefix("export")
        .filter(|rest| rest.starts_with([' ', '\t']))
        .map_or(content, str::trim_start);
    let (key, value) = named.split_once('=')?;
    let key = key.trim_end();
    let is_name = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-');
    if key.is_empty() || !key.chars().all(is_name) {
        return None;
    }
    let prefix = &line[..line.len() - named.len()];
    Some((prefix, key, value.trim_start()))
}

/// The text between the quote at `open` and the one that closes it, and the
/// position after that one. Only a comment may follow.
fn quoted_value(text: &str, open: usize, quote: char) -> io::Result<(&str, usize)> {
    let start = open + quote.len_utf8();
    let mut close = None;
    let mut escaped = false;
    for (offset, ch) in text[start..].char_indices() {
        if ch == quote && !escaped {
            close = Some(start + offset);
            break;
        }
        // Shells end the value here and other loaders don't.
        if ch == quote && quote != '"' {
            return Err(refused(text, start + offset, UNCLEAR_BACKSLASH));
        }
        escaped = ch == '\\' && !escaped;
    }
    let close = close.ok_or_else(|| refused(text, open, NEVER_CLOSED))?;
    let value = &text[start..close];
    refuse_keys_inside(text, start, value)?;

    let after = close + quote.len_utf8();
    let rest = text[after..line_end(text, after)].trim_start();
    if rest.is_empty() || rest.starts_with('#') {
        Ok((value, after))
    } else {
        Err(refused(text, close, TEXT_AFTER_QUOTE))
    }
}

/// Refuses a quoted value with a line that a loader reading one line at a time
/// would take as a sensitive key.
fn refuse_keys_inside(text: &str, start: usize, value: &str) -> io::Result<()> {
    let mut offset = 0;
    for (index, line) in value.split(LINE_ENDS).enumerate() {
        // Base64 padding isn't a value.
        let sets_key = split_assignment(line).is_some_and(|(_, key, inner)| {
            is_sensitive_env_key(key) && !inner.trim_matches('=').trim().is_empty()
        });
        if index > 0 && sets_key {
            return Err(refused(text, start + offset, KEY_INSIDE_VALUE));
        }
        offset += line.len() + 1;
    }
    Ok(())
}

/// The readings of an unquoted value, and the comment after it: a `#` starts
/// one for some loaders, only after a space for others, and never for a few.
fn unquoted_readings<'a>(
    text: &str,
    start: usize,
    raw: &'a str,
) -> io::Result<(Vec<&'a str>, &'a str)> {
    let before_hash = raw.find('#').map_or(raw, |at| &raw[..at]);
    let before_comment = raw
        .match_indices('#')
        .map(|(at, _)| &raw[..at])
        .find(|before| before.ends_with(char::is_whitespace))
        .unwrap_or(raw);
    // Shells join the next line to this one.
    if before_comment.ends_with('\\') {
        return Err(refused(text, start, UNCLEAR_BACKSLASH));
    }
    // After an empty value, the comment is all there is.
    let comment = if raw.starts_with('#') {
        raw
    } else {
        &raw[before_comment.len()..]
    };
    let readings = vec![before_hash.trim_end(), before_comment.trim_end(), raw];
    Ok((readings, comment))
}

/// `text` without its indent, or the byte order mark some editors write.
fn skip_indent(text: &str) -> &str {
    text.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}')
}

/// Where the line that holds `from` ends, before its line end.
fn line_end(text: &str, from: usize) -> usize {
    text[from..]
        .find(LINE_ENDS)
        .map_or(text.len(), |offset| from + offset)
}

/// Where the line after the one that holds `from` starts.
fn next_line(text: &str, from: usize) -> usize {
    let end = line_end(text, from);
    let rest = &text[end..];
    if rest.starts_with("\r\n") {
        end + 2
    } else {
        end + rest.len().min(1)
    }
}

/// The error for the line of `text`, a `.env`, that holds `at`.
pub(crate) fn refused(text: &str, at: usize, why: &str) -> io::Error {
    refused_in(WORKTREE_DOT_ENV, text, at, why)
}

/// The same for the worktree's `file`.
pub(crate) fn refused_in(file: &str, text: &str, at: usize, why: &str) -> io::Error {
    let before = &text[..at];
    let line = 1 + before.matches(LINE_ENDS).count() - before.matches("\r\n").count();
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the agent was not started: line {line} of the worktree's {file} {why}."),
    )
}

#[cfg(test)]
#[path = "env_file_tests.rs"]
mod tests;
