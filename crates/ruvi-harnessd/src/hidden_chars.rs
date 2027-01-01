//! Characters a user would not see in a question: controls, and those that
//! draw nothing or reorder the text around them.

use std::fmt::Write as _;

/// Unicode's `Default_Ignorable_Code_Point`, the interlinear annotation marks
/// and the line and paragraph separators.
const HIDDEN_CHARS: &[(char, char)] = &[
    ('\u{ad}', '\u{ad}'),
    ('\u{34f}', '\u{34f}'),
    ('\u{61c}', '\u{61c}'),
    ('\u{115f}', '\u{1160}'),
    ('\u{17b4}', '\u{17b5}'),
    ('\u{180b}', '\u{180f}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{2028}', '\u{202e}'),
    ('\u{2060}', '\u{206f}'),
    ('\u{3164}', '\u{3164}'),
    ('\u{fe00}', '\u{fe0f}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{ffa0}', '\u{ffa0}'),
    ('\u{fff0}', '\u{fffb}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d173}', '\u{1d17a}'),
    ('\u{e0000}', '\u{e0fff}'),
];

/// Whether `c` is a control character, line breaks and tabs included, or
/// one that draws nothing or reorders the text around it.
#[must_use]
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || HIDDEN_CHARS
            .iter()
            .any(|&(first, last)| (first..=last).contains(&c))
}

/// `text` with every hidden character written as JSON writes it (`\u200b`),
/// so JSON text still means the same.
#[must_use]
pub fn show_hidden(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if is_hidden(c) {
            for unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(shown, "\\u{unit:04x}");
            }
        } else {
            shown.push(c);
        }
    }
    shown
}

/// `text` without its hidden characters. What separates words stays.
#[must_use]
pub fn without_hidden(text: &str) -> String {
    let seen = |c: &char| c.is_whitespace() || !is_hidden(*c);
    text.chars().filter(seen).collect()
}

/// [`show_hidden`], but the lines of `text` stay lines.
#[must_use]
pub fn show_hidden_lines(text: &str) -> String {
    let lines: Vec<String> = text.lines().map(show_hidden).collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{show_hidden, without_hidden};

    #[test]
    fn only_what_can_be_read_stays() {
        let text = "a\u{200b}b\n\tc \u{202e}d\u{e0041}";
        assert_eq!(without_hidden(text), "ab\n\tc d");
    }

    #[test]
    fn hidden_characters_are_shown_and_json_keeps_its_meaning() {
        let input = json!({ "command": "ls \u{202e}a\u{200b}b\u{9b}2J\u{e0041}\n é 日" });
        let shown = show_hidden(&input.to_string());
        assert_eq!(
            shown,
            r#"{"command":"ls \u202ea\u200bb\u009b2J\udb40\udc41\n é 日"}"#
        );
        assert_eq!(serde_json::from_str::<Value>(&shown).unwrap(), input);
    }
}
