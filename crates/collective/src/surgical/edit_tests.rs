//! Tests for anchored surgical edits.

use super::edit::*;
use super::read::{ReadError, read_slice, read_symbol};
use super::read_tests::record;
use super::text_hash;
use crate::cartography::symbol::{FileSymbols, LineSpan, SymbolKind};
use crate::memory::anchor::TaggedHash;

const PATH: &str = "src/lib.rs";
const TEXT: &str = "fn a() {}\n\nfn b() {\n    1\n}\n\nfn c() {}\n";

fn symbols() -> FileSymbols {
    FileSymbols::new(
        PATH.to_owned(),
        vec![
            record("a", SymbolKind::Fn, 1, 1),
            record("b", SymbolKind::Fn, 3, 5),
            record("c", SymbolKind::Fn, 7, 7),
        ],
    )
    .unwrap()
}

fn symbol_target<'a>(
    symbols: &'a FileSymbols,
    name: &'a str,
    expected: &'a TaggedHash,
) -> EditTarget<'a> {
    EditTarget::Symbol {
        symbols,
        qualname: name,
        kind: None,
        expected,
    }
}

#[test]
fn symbol_edit_replaces_exactly_its_lines() {
    // Verifies the core edit: the symbol read is replaced, nothing else
    // moves, and the new region's hash anchors the next edit.
    let symbols = symbols();
    let seen = read_symbol(&symbols, TEXT, "b", None).unwrap();
    let edited = apply_edit(
        PATH,
        TEXT,
        symbol_target(&symbols, "b", &seen.hash),
        "fn b() {\n    2\n}\n",
    )
    .unwrap();
    assert_eq!(
        edited.text,
        "fn a() {}\n\nfn b() {\n    2\n}\n\nfn c() {}\n"
    );
    let region = edited.region.unwrap();
    assert_eq!(region.lines, LineSpan { start: 3, end: 5 });
    assert_eq!(region.hash, text_hash("fn b() {\n    2\n}\n"));
}

#[test]
fn stale_anchor_is_refused_with_the_current_hash() {
    // Verifies an edit from an old view never lands: the agent learns the
    // region changed and must re-read.
    let symbols = symbols();
    let old = text_hash("fn b() {\n    0\n}\n");
    let err = apply_edit(PATH, TEXT, symbol_target(&symbols, "b", &old), "x\n").unwrap_err();
    let current = read_symbol(&symbols, TEXT, "b", None).unwrap().hash;
    assert_eq!(
        err,
        EditError::Stale {
            current: current.as_str().to_owned()
        }
    );
}

#[test]
fn symbol_lookup_failures_pass_through() {
    // Verifies a missing symbol or a stale index refuses the edit, as a
    // read would.
    let symbols = symbols();
    let any = text_hash("");
    let missing = apply_edit(PATH, TEXT, symbol_target(&symbols, "z", &any), "x").unwrap_err();
    assert_eq!(missing, EditError::Read(ReadError::NotFound));
    let stale =
        apply_edit(PATH, "fn a() {}\n", symbol_target(&symbols, "c", &any), "x").unwrap_err();
    assert_eq!(stale, EditError::Read(ReadError::StaleIndex));
}

#[test]
fn replacement_without_its_line_break_is_refused() {
    // Verifies nothing is added on the agent's behalf: a replacement that
    // would join the next line is refused, never silently fixed.
    let seen = read_slice(PATH, TEXT, 1, 1).unwrap();
    let target = EditTarget::Slice {
        start: 1,
        end: 1,
        expected: &seen.hash,
    };
    let err = apply_edit(PATH, TEXT, target, "fn a2() {}").unwrap_err();
    assert_eq!(err, EditError::MissingLineBreak);
    let edited = apply_edit(PATH, TEXT, target, "fn a2() {}\n").unwrap();
    assert!(edited.text.starts_with("fn a2() {}\n\nfn b() {"));
    assert_eq!(edited.region.unwrap().text, "fn a2() {}\n");
}

#[test]
fn empty_replacement_deletes_the_lines() {
    // Verifies deletion leaves no blank line behind and reports no region.
    let seen = read_slice(PATH, TEXT, 6, 7).unwrap();
    let target = EditTarget::Slice {
        start: 6,
        end: 7,
        expected: &seen.hash,
    };
    let edited = apply_edit(PATH, TEXT, target, "").unwrap();
    assert_eq!(edited.text, "fn a() {}\n\nfn b() {\n    1\n}\n");
    assert_eq!(edited.region, None);
}

#[test]
fn last_line_without_break_stays_without_one() {
    // Verifies the end of a file without a final newline keeps its form.
    let text = "a\nb";
    let seen = read_slice(PATH, text, 2, 2).unwrap();
    let target = EditTarget::Slice {
        start: 2,
        end: 2,
        expected: &seen.hash,
    };
    assert_eq!(apply_edit(PATH, text, target, "c").unwrap().text, "a\nc");
}

#[test]
fn multi_line_replacement_reports_every_line_it_now_occupies() {
    // Verifies the reported region covers the whole replacement, so its hash
    // anchors the next edit without a re-read.
    let seen = read_slice(PATH, TEXT, 7, 7).unwrap();
    let target = EditTarget::Slice {
        start: 7,
        end: 7,
        expected: &seen.hash,
    };
    let edited = apply_edit(PATH, TEXT, target, "fn c() {\n}\n").unwrap();
    let region = edited.region.unwrap();
    assert_eq!(region.lines, LineSpan { start: 7, end: 8 });
    let follow = EditTarget::Slice {
        start: 7,
        end: 8,
        expected: &region.hash,
    };
    assert!(apply_edit(PATH, &edited.text, follow, "fn c() {}\n").is_ok());
}

#[test]
fn edit_cannot_grow_a_file_past_the_index_cap() {
    // Verifies an edited file stays parseable by the indexer.
    let seen = read_slice(PATH, TEXT, 4, 4).unwrap();
    let target = EditTarget::Slice {
        start: 4,
        end: 4,
        expected: &seen.hash,
    };
    let big = format!("{}\n", "x".repeat(MAX_EDITED_BYTES));
    let err = apply_edit(PATH, TEXT, target, &big).unwrap_err();
    assert_eq!(err, EditError::TooLarge);
}
