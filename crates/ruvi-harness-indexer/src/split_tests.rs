//! Tests for cutting a file into parts.

use std::fmt::Write as _;

use crate::precheck::outline;
use crate::split::{PARALLEL_MIN_BYTES, PartPlan, opens_container, plan, plan_lines, starts_item};

/// Threads the plans in these tests are made for.
const THREADS: usize = 4;

fn plans(source: &str) -> Vec<PartPlan> {
    plan(
        source,
        &outline(source.as_bytes()).expect("shallow"),
        THREADS,
    )
}

/// Functions enough to make a file past [`PARALLEL_MIN_BYTES`].
fn functions(prefix: &str) -> String {
    let mut source = String::new();
    let mut index = 0;
    while source.len() < PARALLEL_MIN_BYTES * 2 {
        write!(
            source,
            "{prefix}fn f{index}(x: u32) -> u32 {{\n    x + {index}\n}}\n\n"
        )
        .expect("writes to a String");
        index += 1;
    }
    source
}

#[test]
fn small_files_and_one_thread_stay_whole() {
    // Verifies the file stays one part where threads would not pay off.
    let small = "fn f() {}\nfn g() {}\n";
    assert_eq!(plans(small), vec![PartPlan::Items(0..small.len())]);
    let large = functions("");
    let outline = outline(large.as_bytes()).expect("shallow");
    assert_eq!(plan(&large, &outline, 1).len(), 1);
}

#[test]
fn items_parts_cover_the_file_in_order() {
    // Verifies the cuts fall between items and no byte is lost or repeated.
    let source = functions("");
    let parts = plans(&source);
    assert!(parts.len() > 1, "{parts:?}");
    let mut next = 0;
    for part in &parts {
        let PartPlan::Items(range) = part else {
            panic!("members part in a file of functions: {part:?}");
        };
        assert_eq!(range.start, next);
        assert!(starts_item(&source.as_bytes()[range.start..]) || range.start == 0);
        next = range.end;
    }
    assert_eq!(next, source.len());
}

#[test]
fn a_large_impl_is_cut_between_its_members() {
    // Verifies a container larger than a part's share becomes members
    // parts that share its header, the first and last marked, and that each
    // part's text keeps the file's line numbers.
    let body = functions("    ");
    let source = format!("use a::b;\n\nimpl<T> Trait for S<T> {{\n{body}}}\n");
    let parts = plans(&source);
    let members: Vec<_> = parts
        .iter()
        .filter(|part| matches!(part, PartPlan::Members { .. }))
        .collect();
    assert!(members.len() > 1, "{parts:?}");
    assert!(matches!(
        members.first(),
        Some(PartPlan::Members {
            first: true,
            last: false,
            ..
        })
    ));
    assert!(matches!(
        members.last(),
        Some(PartPlan::Members {
            first: false,
            last: true,
            ..
        })
    ));
    for part in members {
        let (text, lines_before) = part.text(&source);
        assert!(
            text.trim_start().starts_with("impl<T> Trait for S<T> {"),
            "{text}"
        );
        let PartPlan::Members { members, .. } = part else {
            unreachable!("filtered above");
        };
        let newlines = |text: &str| text.matches('\n').count();
        let member_line = newlines(&source[..members.start]);
        let line_in_text = text
            .find(&source[members.clone()])
            .map(|at| newlines(&text[..at]));
        assert_eq!(
            line_in_text.map(|line| line + lines_before),
            Some(member_line)
        );
    }
}

#[test]
fn large_functions_are_never_cut() {
    // Verifies a function body, which would still parse when cut between
    // statements, stays in one part.
    let mut body = String::new();
    while body.len() < PARALLEL_MIN_BYTES * 2 {
        body.push_str("    let x = 1;\n");
    }
    let source = format!("fn big() {{\n{body}}}\n");
    assert!(
        plans(&source)
            .iter()
            .all(|part| matches!(part, PartPlan::Items(_)))
    );
}

#[test]
fn only_outer_items_start_a_part() {
    // Verifies a cut is taken only where an outer item begins: inner
    // attributes and doc comments, or code that goes on, are no start.
    for rest in [
        "fn f() {}",
        "  #[test]\nfn f() {}",
        "// note\n/* a /* b */ */ pub fn f() {}",
        "/// doc\nfn f() {}",
    ] {
        assert!(starts_item(rest.as_bytes()), "{rest}");
    }
    for rest in [
        "//! inner",
        "/*! inner */",
        "#![allow(x)]",
        ";",
        ".map(f)",
        "/* open",
        "",
    ] {
        assert!(!starts_item(rest.as_bytes()), "{rest}");
    }
}

#[test]
fn containers_are_told_apart_by_their_keyword() {
    // Verifies which headers are cut between members.
    for header in [
        "impl S {",
        "pub(crate) unsafe impl<T> Send for S<T> {",
        "#[cfg(test)]\nmod tests {",
        "/// doc\npub trait T: U {",
    ] {
        assert!(opens_container(header.as_bytes()), "{header}");
    }
    for header in [
        "fn f() {",
        "pub struct S {",
        "macro_rules! m {",
        "#[cfg(test)]\nfn f() {",
        "#[x(",
        "",
    ] {
        assert!(!opens_container(header.as_bytes()), "{header}");
    }
}

#[test]
fn plan_lines_matches_per_part_text_for_items_and_members() {
    // Verifies the single forward pass in `plan_lines` produces identical
    // `lines_before` and materialized text to `PartPlan::text`.
    let items_source = format!("use std::fmt;\n\n{}", functions(""));
    let members_source = format!(
        "use a::b;\n\nimpl<T> Trait for S<T> {{\n{}}}\n\nfn tail() {{}}\n",
        functions("    ")
    );
    for source in [items_source, members_source] {
        let parts = plans(&source);
        assert!(parts.len() > 1);
        let precomputed = plan_lines(&source, &parts);
        assert_eq!(precomputed.len(), parts.len());
        for (part, lines) in parts.iter().zip(precomputed) {
            let (expected_text, expected_lines_before) = part.text(&source);
            assert_eq!(lines.lines_before, expected_lines_before);
            assert_eq!(part.text_with_lines(&source, lines), expected_text);
        }
    }
}
