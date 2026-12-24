use super::*;

fn found(text: &str) -> Vec<char> {
    hidden_chars(text).into_iter().collect()
}

#[test]
fn ordinary_text_and_emoji_have_none() {
    for text in [
        "let x = 1;\tdone",
        "café 日本語 שלום مرحبا",
        "👨\u{200d}👩\u{200d}👧",
        "🧑🏽\u{200d}💻",
        "🏳\u{fe0f}\u{200d}🌈",
        "❤\u{fe0f} ✓\u{fe0e} ℹ\u{fe0f}",
        "1\u{fe0f}\u{20e3}",
        "🙂\u{200d}↔\u{fe0f}",
    ] {
        assert_eq!(found(text), [], "{text}");
    }
}

#[test]
fn hidden_characters_are_found_once_each() {
    assert_eq!(
        found("a\u{202e}b\u{200b}c\u{200b}"),
        ['\u{200b}', '\u{202e}']
    );
    assert_eq!(found("a\u{1b}[31m"), ['\u{1b}']);
}

/// What makes an emoji counts next to a letter, doubled, or at the end.
#[test]
fn emoji_characters_out_of_place_are_found() {
    for text in [
        "a\u{200d}b",
        "🦀\u{200d}",
        "🦀\u{200d}\u{200d}🦀",
        "🦀\u{200d}a",
        "→\u{200d}→",
        "a\u{fe0f}",
        "=\u{fe0f}",
        "1\u{fe0f}",
        "❤\u{fe0f}\u{fe0f}",
        "❤\u{fe01}",
        "🦀\u{e0061}",
        "\u{fe0f}",
    ] {
        assert_eq!(found(text).len(), 1, "{text:?}");
    }
}

#[test]
fn only_lines_the_old_text_lacks_are_listed() {
    let old = "one\nfa\u{200c}rsi\nthree\n";
    assert_eq!(hidden_lines(old, "new\none\nfa\u{200c}rsi\n"), []);
    assert_eq!(
        hidden_lines(old, "one\nfa\u{200c}rsi\nth\u{202e}ree\n"),
        [HiddenLine {
            line: 3,
            chars: BTreeSet::from(['\u{202e}']),
        }]
    );
}

/// The old text has the line once, so a copy of it is new.
#[test]
fn a_second_copy_of_an_old_line_is_new() {
    let lines = hidden_lines("a\u{200b}\n", "a\u{200b}\na\u{200b}\n");
    assert_eq!(lines.iter().map(|l| l.line).collect::<Vec<_>>(), [2]);
}

#[test]
fn windows_line_ends_are_not_hidden_characters() {
    assert_eq!(hidden_lines("", "one\r\ntwo\r\n"), []);
}
