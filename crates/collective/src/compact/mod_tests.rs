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
