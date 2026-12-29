use super::*;

/// Verifies control characters (escapes, carriage returns) never reach the
/// agent, so hostile output cannot redraw or hide lines.
#[test]
fn clean_line_replaces_control_characters() {
    assert_eq!(clean_line("a\u{1b}[31mb\rc\td"), "a [31mb c d");
}

/// Verifies the length cap, so one huge line cannot fill the context.
#[test]
fn clean_line_cuts_long_lines() {
    let long = "x".repeat(MAX_LINE_CHARS + 10);
    let cleaned = clean_line(&long);
    assert_eq!(
        cleaned.chars().count(),
        MAX_LINE_CHARS + ELLIPSIS.chars().count()
    );
    assert!(cleaned.ends_with(ELLIPSIS));
}

/// Verifies a line exactly at the cap is kept whole, without a marker.
#[test]
fn clean_line_keeps_line_at_cap() {
    let exact = "y".repeat(MAX_LINE_CHARS);
    assert_eq!(clean_line(&exact), exact);
}

/// Verifies trailing whitespace is dropped and multibyte text is cut on a
/// character boundary rather than panicking.
#[test]
fn clean_line_trims_and_handles_multibyte() {
    assert_eq!(clean_line("héllo  \n"), "héllo");
    let wide = "é".repeat(MAX_LINE_CHARS + 1);
    assert!(clean_line(&wide).ends_with(ELLIPSIS));
}

/// Verifies `max == 0` always returns `0` for empty, ASCII, and multi-byte text.
#[test]
fn floor_char_boundary_zero_max() {
    assert_eq!(floor_char_boundary("", 0), 0);
    assert_eq!(floor_char_boundary("hello", 0), 0);
    assert_eq!(floor_char_boundary("🦀rust", 0), 0);
}

/// Verifies `max >= text.len()` clamps to `text.len()`.
#[test]
fn floor_char_boundary_at_or_past_len() {
    assert_eq!(floor_char_boundary("", 5), 0);
    assert_eq!(floor_char_boundary("hello", 5), 5);
    assert_eq!(floor_char_boundary("hello", 100), 5);
    assert_eq!(floor_char_boundary("héllo🦀", usize::MAX), "héllo🦀".len());
}

/// Verifies ASCII strings return the exact byte offset up to their length.
#[test]
fn floor_char_boundary_ascii() {
    let text = "abcdef";
    for max in 0..=text.len() {
        assert_eq!(floor_char_boundary(text, max), max);
    }
}

/// Verifies multi-byte UTF-8 characters (2-, 3-, and 4-byte) floor to the
/// preceding character boundary without splitting a code point.
#[test]
fn floor_char_boundary_multibyte_utf8() {
    // 'a' (1B: 0..1), 'é' (2B: 1..3), 'あ' (3B: 3..6), '🦀' (4B: 6..10)
    let text = "aéあ🦀";
    let expected = [0, 1, 1, 3, 3, 3, 6, 6, 6, 6, 10, 10];
    for (max, want) in expected.into_iter().enumerate() {
        let got = floor_char_boundary(text, max);
        assert_eq!(got, want, "max={max}");
        assert!(text.is_char_boundary(got));
    }
}
