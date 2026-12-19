//! Tests for `read_symbol` and `read_slice`.

use super::read::*;
use super::text_hash;
use crate::cartography::ast1::Ast1Hasher;
use crate::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};

const PATH: &str = "src/store.rs";
const TEXT: &str = "use std::fs;\n\nstruct Store;\n\nimpl Store {\n    fn save(&self) {}\n}\n";

pub(super) fn record(qualname: &str, kind: SymbolKind, start: u32, end: u32) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(qualname).unwrap();
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind,
        hash: hasher.finish().unwrap(),
        lines: LineSpan { start, end },
    }
}

fn symbols() -> FileSymbols {
    FileSymbols::new(
        PATH.to_owned(),
        vec![
            record("Store", SymbolKind::Struct, 3, 3),
            record("Store", SymbolKind::Impl, 5, 7),
            record("Store::save", SymbolKind::Method, 6, 6),
        ],
    )
    .unwrap()
}

#[test]
fn symbol_read_returns_exact_lines_and_their_hash() {
    // Verifies the excerpt is the symbol's lines byte for byte, endings
    // included, so an edit can be anchored on the same hash.
    let excerpt = read_symbol(&symbols(), TEXT, "Store", Some(SymbolKind::Impl)).unwrap();
    assert_eq!(excerpt.text, "impl Store {\n    fn save(&self) {}\n}\n");
    assert_eq!(excerpt.lines, LineSpan { start: 5, end: 7 });
    assert_eq!(excerpt.hash, text_hash(&excerpt.text));
    assert_eq!(excerpt.path, PATH);
}

#[test]
fn symbol_without_kind_is_found_when_the_name_is_unique() {
    // Verifies the kind is optional for a unique name, which is the usual
    // case and saves the agent a lookup.
    let excerpt = read_symbol(&symbols(), TEXT, "Store::save", None).unwrap();
    assert_eq!(excerpt.text, "    fn save(&self) {}\n");
}

#[test]
fn shared_name_without_kind_is_refused_not_guessed() {
    // Verifies a struct and its impl are never told apart by position.
    let err = read_symbol(&symbols(), TEXT, "Store", None).unwrap_err();
    assert_eq!(err, ReadError::Ambiguous(2));
}

#[test]
fn missing_symbol_is_not_found() {
    // Verifies an unknown name or a wrong kind fails instead of reading
    // something else.
    assert_eq!(
        read_symbol(&symbols(), TEXT, "Missing", None).unwrap_err(),
        ReadError::NotFound
    );
    assert_eq!(
        read_symbol(&symbols(), TEXT, "Store::save", Some(SymbolKind::Fn)).unwrap_err(),
        ReadError::NotFound
    );
}

#[test]
fn span_past_the_text_means_a_stale_index() {
    // Verifies a symbol list from other bytes fails closed rather than
    // returning whatever lines are there.
    let err = read_symbol(&symbols(), "struct Store;\n", "Store::save", None).unwrap_err();
    assert_eq!(err, ReadError::StaleIndex);
}

#[test]
fn oversized_symbol_is_refused_with_its_span() {
    // Verifies a symbol over the read limit names its span, so the agent
    // can read the part it needs with read_slice.
    let big = FileSymbols::new(
        PATH.to_owned(),
        vec![record("huge", SymbolKind::Fn, 1, MAX_READ_LINES + 1)],
    )
    .unwrap();
    let err = read_symbol(&big, TEXT, "huge", None).unwrap_err();
    assert_eq!(
        err,
        ReadError::TooLong {
            start: 1,
            end: MAX_READ_LINES + 1
        }
    );
}

#[test]
fn slice_cuts_an_end_past_the_file_and_keeps_a_missing_final_newline() {
    // Verifies "to the end" needs no line count, and the last line keeps
    // its exact bytes even without a trailing newline.
    let excerpt = read_slice(PATH, "a\nb\nc", 2, u32::MAX - 1).unwrap();
    assert_eq!(excerpt.text, "b\nc");
    assert_eq!(excerpt.lines, LineSpan { start: 2, end: 3 });
}

#[test]
fn slice_outside_the_file_is_refused() {
    // Verifies line 0, a reversed range and a start past the end all fail.
    for (start, end) in [(0, 1), (3, 2), (9, 9)] {
        let err = read_slice(PATH, TEXT, start, end).unwrap_err();
        assert!(matches!(err, ReadError::OutOfRange { .. }), "{start}-{end}");
    }
}

#[test]
fn slice_over_the_limit_is_refused() {
    // Verifies one read never returns more than MAX_READ_LINES lines.
    let text = "x\n".repeat(usize::try_from(MAX_READ_LINES).unwrap() + 1);
    assert!(read_slice(PATH, &text, 1, MAX_READ_LINES).is_ok());
    assert!(matches!(
        read_slice(PATH, &text, 1, MAX_READ_LINES + 1),
        Err(ReadError::TooLong { .. })
    ));
}

#[test]
fn render_puts_one_header_line_before_the_text() {
    // Verifies the header carries path, span and hash on one line, and the
    // UNCHANGED form is that line alone with another keyword.
    let excerpt = read_slice(PATH, TEXT, 3, 3).unwrap();
    let hash = excerpt.hash.as_str().to_owned();
    assert_eq!(
        excerpt.render(),
        format!("TEXT src/store.rs L3-3 {hash}\nstruct Store;\n")
    );
    assert_eq!(
        excerpt.render_unchanged(),
        format!("UNCHANGED src/store.rs L3-3 {hash}\n")
    );
    assert!(excerpt.matches(&text_hash("struct Store;\n")));
}

#[test]
fn hostile_path_cannot_break_the_header() {
    // Verifies a newline or space in a file name cannot add a line or shift
    // the header's fields.
    let excerpt = read_slice("a b\nTEXT x", "line\n", 1, 1).unwrap();
    assert!(excerpt.render().starts_with("TEXT a?b?TEXT?x L1-1 "));
    assert_eq!(excerpt.render().lines().count(), 2);
}
