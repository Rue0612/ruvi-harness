//! Reads one word of a shell script, the way a shell takes a variable's value.
//!
//! Nothing is run or expanded. Where a quote or an expansion is never closed,
//! it ends with its line.

use crate::env_file::{QUOTES, unescape};

/// Characters that end a word outside quotes.
const WORD_ENDS: [char; 7] = [';', '&', '|', '(', ')', '<', '>'];
/// Characters that a backslash escapes between double quotes.
const ESCAPED_IN_QUOTES: [char; 4] = ['$', '`', '"', '\\'];

/// One word of a script.
#[derive(Debug)]
pub(crate) struct ShellWord<'a> {
    /// The word as written.
    pub(crate) written: &'a str,
    /// The word without its quotes and escapes, and with its expansions as
    /// written.
    value: String,
    /// Whether the shell puts something from elsewhere into it.
    expands: bool,
}

impl ShellWord<'_> {
    /// Whether the whole word comes from a variable or a command.
    pub(crate) fn is_expansion(&self) -> bool {
        self.expands && expansion_len(&self.value) == self.value.len()
    }

    /// The word's value, or the default written in it when it is a variable;
    /// `None` when all of it comes from elsewhere.
    pub(crate) fn value_or_default(&self) -> Option<String> {
        if self.is_expansion() {
            default_of(&self.value)
        } else {
            Some(self.value.clone())
        }
    }

    /// The same, when nothing from elsewhere is added to it.
    pub(crate) fn known_value(&self) -> Option<String> {
        if self.is_expansion() {
            default_of(&self.value).filter(|value| !value.contains(['$', '`']))
        } else {
            (!self.expands).then(|| self.value.clone())
        }
    }
}

/// The `text` of `${NAME:-text}` or `${NAME:=text}`, also without the `:`.
fn default_of(expansion: &str) -> Option<String> {
    let inner = expansion.strip_prefix("${")?.strip_suffix('}')?;
    let rest = inner.trim_start_matches(|ch: char| ch.is_ascii_alphanumeric() || ch == '_');
    let text = rest
        .strip_prefix(':')
        .unwrap_or(rest)
        .strip_prefix(['-', '='])?;
    Some(text.trim_matches(QUOTES).to_owned())
}

/// The word at the start of `text`; empty when there is none.
pub(crate) fn read_word(text: &str) -> ShellWord<'_> {
    let mut value = String::new();
    let mut expands = false;
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        let rest = &text[at..];
        let after = &rest[ch.len_utf8()..];
        let expansion = expansion_len(rest);
        at += if let Some(quoted) = rest.strip_prefix("$'") {
            let inner = until_quote(quoted, '\'', at == 0, true);
            value.push_str(&unescape(inner));
            2 + closed_len(quoted, inner)
        } else if expansion > 0 {
            expands = true;
            value.push_str(&rest[..expansion]);
            expansion
        } else if ch == '\'' {
            let inner = until_quote(after, ch, at == 0, false);
            value.push_str(inner);
            1 + closed_len(after, inner)
        } else if ch == '"' {
            let inner = until_quote(after, ch, at == 0, true);
            expands |= push_double_quoted(&mut value, inner);
            1 + closed_len(after, inner)
        } else if ch == '\\' {
            let escaped = after.chars().next();
            value.extend(escaped.filter(|next| *next != '\n'));
            1 + escaped.map_or(0, char::len_utf8)
        } else if ch.is_whitespace() || WORD_ENDS.contains(&ch) {
            break;
        } else {
            value.push(ch);
            ch.len_utf8()
        };
    }
    ShellWord {
        written: &text[..at],
        value,
        expands,
    }
}

/// `text` up to the `quote` that closes it, or to the end of its line. Only a
/// quote that opens the word may span lines: a later one may as well be the
/// end of a quote that opened before the word.
fn until_quote(text: &str, quote: char, may_span_lines: bool, escapes: bool) -> &str {
    let line = first_line(text);
    let searched = if may_span_lines { text } else { line };
    let mut at = 0;
    while let Some(ch) = searched[at..].chars().next() {
        if ch == quote {
            return &searched[..at];
        }
        let expansion = if quote == '"' {
            expansion_len(&searched[at..])
        } else {
            0
        };
        at += ch.len_utf8().max(expansion);
        if escapes && ch == '\\' {
            at += searched[at..].chars().next().map_or(0, char::len_utf8);
        }
    }
    line
}

/// How much of `text` the quoted `inner` takes, with its closing quote.
fn closed_len(text: &str, inner: &str) -> usize {
    let is_closed = text[inner.len()..].starts_with(['\'', '"']);
    inner.len() + usize::from(is_closed)
}

/// Adds the value of a double-quoted text, and tells whether it expands.
fn push_double_quoted(value: &mut String, inner: &str) -> bool {
    let mut expands = false;
    let mut at = 0;
    while let Some(ch) = inner[at..].chars().next() {
        let rest = &inner[at..];
        let expansion = expansion_len(rest);
        let escaped = rest[ch.len_utf8()..].chars().next();
        if expansion > 0 {
            expands = true;
            value.push_str(&rest[..expansion]);
            at += expansion;
        } else if let ('\\', Some(next)) = (ch, escaped)
            && (next == '\n' || ESCAPED_IN_QUOTES.contains(&next))
        {
            value.extend(Some(next).filter(|next| *next != '\n'));
            at += 1 + next.len_utf8();
        } else {
            value.push(ch);
            at += ch.len_utf8();
        }
    }
    expands
}

/// The length of the expansion that starts `text`; 0 when none does. It is
/// only looked for in its line, so that a file is read in linear time.
fn expansion_len(text: &str) -> usize {
    if !text.starts_with(['`', '$']) {
        return 0;
    }
    let text = first_line(text);
    if let Some(command) = text.strip_prefix('`') {
        return command.find('`').map_or(text.len(), |end| end + 2);
    }
    let Some(rest) = text.strip_prefix('$') else {
        return 0;
    };
    match rest.chars().next() {
        Some('(') => 1 + balanced_len(rest, '(', ')'),
        Some('{') => 1 + balanced_len(rest, '{', '}'),
        Some(ch) if ch.is_ascii_alphanumeric() || ch == '_' => {
            let is_name = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
            text.len() - rest.trim_start_matches(is_name).len()
        }
        _ => 0,
    }
}

/// The length of `text` up to the `close` of the `open` that starts it, or all
/// of it.
fn balanced_len(text: &str, open: char, close: char) -> usize {
    let mut depth = 0_usize;
    for (at, ch) in text.char_indices() {
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return at + ch.len_utf8();
            }
        }
    }
    text.len()
}

fn first_line(text: &str) -> &str {
    text.split('\n').next().unwrap_or_default()
}
