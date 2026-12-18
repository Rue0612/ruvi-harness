//! Tests for the bracket-depth pre-check.

use crate::precheck::{MAX_BRACKET_DEPTH, outline, within_depth};

fn nested(open: &str, close: &str, depth: usize) -> String {
    format!("{}{}", open.repeat(depth), close.repeat(depth))
}

#[test]
fn depth_up_to_the_cap_passes_and_one_more_fails() {
    // Verifies the cap is exact for every bracket kind, so the limit the
    // parse stack is sized for is the one enforced.
    for (open, close) in [("(", ")"), ("[", "]"), ("{", "}")] {
        assert!(within_depth(
            nested(open, close, MAX_BRACKET_DEPTH).as_bytes()
        ));
        assert!(!within_depth(
            nested(open, close, MAX_BRACKET_DEPTH + 1).as_bytes()
        ));
    }
}

#[test]
fn sequential_groups_do_not_accumulate() {
    // Verifies closing brackets lower the depth, so long but flat files pass.
    let flat = "fn f() { g(); }\n".repeat(10_000);
    assert!(within_depth(flat.as_bytes()));
}

#[test]
fn brackets_inside_comments_and_literals_are_ignored() {
    // Verifies the scanner skips what the lexer skips: real code with many
    // brackets in strings or comments must not be refused.
    let opens = "(".repeat(MAX_BRACKET_DEPTH + 1);
    for wrapped in [
        format!("// {opens}\nfn f() {{}}"),
        format!("/* /* {opens} */ */ fn f() {{}}"),
        format!("const S: &str = \"{opens}\";"),
        format!("const S: &str = \"\\\"{opens}\";"),
        format!("const S: &str = r#\"\"{opens}\"#;"),
        format!("const S: &[u8] = br\"{opens}\";"),
        format!("const S: &[u8] = b\"{opens}\";"),
        format!("const S: &CStr = c\"{opens}\";"),
    ] {
        assert!(within_depth(wrapped.as_bytes()), "refused: {wrapped}");
    }
}

#[test]
fn closers_hidden_in_literals_cannot_mask_real_depth() {
    // Verifies the bypass the pre-check exists to stop: closing brackets in
    // a comment, string or char literal must not cancel real open brackets,
    // or deep nesting would reach `syn`.
    let half = MAX_BRACKET_DEPTH / 2 + 1;
    let opens = "(".repeat(half);
    let closes = ")".repeat(half);
    for hidden in [
        format!("/* {closes} */"),
        format!("// {closes}\n"),
        format!("\"{closes}\""),
        format!("r##\"{closes}\"##"),
        "')' ".repeat(half),
        "b')' ".repeat(half),
    ] {
        let source = format!("{opens}{hidden}{opens}");
        assert!(!within_depth(source.as_bytes()), "accepted: {source}");
    }
}

#[test]
fn lifetimes_and_raw_identifiers_are_not_literals() {
    // Verifies `'a` is a lifetime (not the start of a char literal that
    // would swallow brackets), `r#match` is a raw identifier, and an
    // identifier merely ending in `r` or `b` starts no literal.
    let opens = "(".repeat(MAX_BRACKET_DEPTH + 1);
    for source in [
        format!("fn f<'a>(x: &'a str) {opens}"),
        format!("let r#match = 1; {opens}"),
        format!("fooer#\"\" {opens}"),
        format!("let x = 'a'; 'outer: loop {opens}"),
        format!("let c = '\\''; {opens}"),
        format!("let c = 'é'; {opens}"),
    ] {
        assert!(!within_depth(source.as_bytes()), "accepted: {source}");
    }
}

#[test]
fn outline_marks_item_ends_member_ends_and_top_level_opens() {
    // Verifies the offsets the parts are cut at: just after each top-level
    // `}` or `;`, just after each member's end one level in, and just after
    // each top-level `{`; brackets inside strings and comments do not count.
    let source = "use a;\nimpl S {\n    fn f() { \"}\" }\n    const C: u8 = 1;\n}\n// }\n";
    let outline = outline(source.as_bytes()).expect("shallow");
    let after = |needle: &str| source.find(needle).expect("in source") + needle.len();
    assert_eq!(
        outline.ends,
        vec![after("use a;"), source.rfind("}\n//").unwrap() + 1]
    );
    assert_eq!(outline.member_ends, vec![after("\"}\" }"), after("= 1;")]);
    assert_eq!(outline.opens, vec![after("impl S {")]);
}
