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
fn missing_final_line_break_is_added_back() {
    // Verifies a replacement without a trailing newline cannot join the
    // next line onto it.
    let seen = read_slice(PATH, TEXT, 1, 1).unwrap();
    let target = EditTarget::Slice {
        start: 1,
        end: 1,
        expected: &seen.hash,
    };
    let edited = apply_edit(PATH, TEXT, target, "fn a2() {}").unwrap();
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
fn text_edit_needs_exactly_one_occurrence() {
    // Verifies the string anchor: unique replaces, missing or repeated
    // (overlapping included) is refused, empty is refused.
    let edited = apply_edit(PATH, TEXT, EditTarget::Text { old: "    1" }, "    9").unwrap();
    assert!(edited.text.contains("    9\n"));
    let region = edited.region.unwrap();
    assert_eq!(region.lines, LineSpan { start: 4, end: 4 });
    assert_eq!(
        apply_edit(PATH, TEXT, EditTarget::Text { old: "fn " }, "x").unwrap_err(),
        EditError::NotUnique(2)
    );
    assert_eq!(
        apply_edit(PATH, TEXT, EditTarget::Text { old: "nope" }, "x").unwrap_err(),
        EditError::NotUnique(0)
    );
    assert_eq!(
        apply_edit(PATH, "aaa", EditTarget::Text { old: "aa" }, "b").unwrap_err(),
        EditError::NotUnique(2)
    );
    assert_eq!(
        apply_edit(PATH, TEXT, EditTarget::Text { old: "" }, "x").unwrap_err(),
        EditError::EmptyAnchor
    );
}

#[test]
fn multi_line_text_edit_reports_every_line_it_touches() {
    // Verifies the reported region covers the whole replacement, so its hash
    // can anchor a following line-range edit.
    let edited = apply_edit(
        PATH,
        TEXT,
        EditTarget::Text { old: "fn c() {}" },
        "fn c() {\n}",
    )
    .unwrap();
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
    let big = "x".repeat(MAX_EDITED_BYTES);
    let err = apply_edit(PATH, TEXT, EditTarget::Text { old: "    1" }, &big).unwrap_err();
    assert_eq!(err, EditError::TooLarge);
}

#[test]
fn utf8_text_edits_stay_on_char_boundaries() {
    // Verifies overlapping search steps by whole characters, so multibyte
    // text never panics on a split code point.
    let text = "ééé\n";
    assert_eq!(
        apply_edit(PATH, text, EditTarget::Text { old: "éé" }, "e").unwrap_err(),
        EditError::NotUnique(2)
    );
    let edited = apply_edit(PATH, text, EditTarget::Text { old: "ééé" }, "è").unwrap();
    assert_eq!(edited.text, "è\n");
}
