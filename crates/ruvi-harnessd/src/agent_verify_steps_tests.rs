//! How the parser helper's answers read as the syntax step's result.

use collective::cartography::refs::FileRefs;
use collective::cartography::wire::SkipReason as HelperSkip;
use collective::verify::StepStatus;

use super::{syntax_result, unformatted_file};
use crate::cartography::{BlobIndex, SkipCause};

fn parses() -> BlobIndex {
    BlobIndex::Symbols {
        symbols: Vec::new(),
        refs: FileRefs::default(),
    }
}

/// A parse error fails the step and names the file; a file that was not
/// read, or that the helper could not answer for, is listed as not
/// checked without failing the step on its own.
#[test]
fn helper_answers_map_to_the_step() {
    let files: [(&str, Option<&[u8]>); 4] = [
        ("a.rs", Some(b"ok")),
        ("b.rs", Some(b"fn (")),
        ("c.rs", None),
        ("d.rs", Some(b"slow")),
    ];
    let answers = [
        parses(),
        BlobIndex::Skipped(SkipCause::Helper(HelperSkip::ParseError)),
        BlobIndex::Skipped(SkipCause::TimedOut),
    ];
    let result = syntax_result(&files, &answers);
    assert_eq!(result.status, StepStatus::Failed);
    assert_eq!(result.summary, "1 of 4 Rust files parse, 2 not checked");
    assert_eq!(
        result.details,
        [
            "b.rs: does not parse",
            "c.rs: not checked, unreadable or too large",
            "d.rs: not checked, the parser did not answer",
        ]
    );
}

/// Only checked-and-clean files: the step passes.
#[test]
fn all_parsing_passes() {
    let files: [(&str, Option<&[u8]>); 1] = [("a.rs", Some(b"ok"))];
    let result = syntax_result(&files, &[parses()]);
    assert_eq!(result.status, StepStatus::Passed);
}

/// rustfmt's `Diff in` lines become worktree-relative file names.
#[test]
fn diff_lines_become_relative_files() {
    assert_eq!(unformatted_file("/w/src/a b.rs:12:", "/w"), "src/a b.rs");
    assert_eq!(unformatted_file("src/c.rs:1:", "/w"), "src/c.rs");
}
