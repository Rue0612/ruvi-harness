use std::cell::Cell;
use std::collections::HashMap;

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};

use super::{
    FileSides, HoldReason, JoinError, JoinOutcome, JoinSide, LineMergeOutcome, LineMerger,
    MarkedSymbol, SymbolHoldReason, SymbolParser, join_file, join_file_default,
};
use crate::review::BINARY_PROBE_BYTES;

fn ast_hash(tag: &str) -> collective::memory::anchor::TaggedHash {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(tag).unwrap();
    hasher.finish().unwrap()
}

fn sym(qualname: &str, kind: SymbolKind, tag: &str) -> SymbolRecord {
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind,
        hash: ast_hash(tag),
        lines: LineSpan { start: 1, end: 1 },
    }
}

struct StubMerger {
    outcome: LineMergeOutcome,
    calls: Cell<usize>,
}

impl StubMerger {
    fn clean(text: &str) -> Self {
        Self {
            outcome: LineMergeOutcome::Clean(text.as_bytes().to_vec()),
            calls: Cell::new(0),
        }
    }

    fn clean_bytes(bytes: Vec<u8>) -> Self {
        Self {
            outcome: LineMergeOutcome::Clean(bytes),
            calls: Cell::new(0),
        }
    }

    fn conflict() -> Self {
        Self {
            outcome: LineMergeOutcome::Conflict,
            calls: Cell::new(0),
        }
    }

    fn too_large() -> Self {
        Self {
            outcome: LineMergeOutcome::TooLarge,
            calls: Cell::new(0),
        }
    }
}

impl LineMerger for StubMerger {
    fn merge_3way(
        &self,
        _base: &[u8],
        _current: &[u8],
        _other: &[u8],
    ) -> Result<LineMergeOutcome, JoinError> {
        self.calls.set(self.calls.get() + 1);
        Ok(self.outcome.clone())
    }
}

struct MapParser {
    entries: HashMap<Vec<u8>, Option<Vec<SymbolRecord>>>,
    calls: Cell<usize>,
}

impl MapParser {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            calls: Cell::new(0),
        }
    }

    fn with_symbols(mut self, text: &str, records: Vec<SymbolRecord>) -> Self {
        self.entries.insert(text.as_bytes().to_vec(), Some(records));
        self
    }

    fn with_parse_failure(mut self, text: &str) -> Self {
        self.entries.insert(text.as_bytes().to_vec(), None);
        self
    }
}

impl SymbolParser for MapParser {
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError> {
        self.calls.set(self.calls.get() + 1);
        match self.entries.get(bytes) {
            Some(Some(records)) => Ok(Some(
                FileSymbols::new(path.to_owned(), records.clone()).unwrap(),
            )),
            Some(None) | None => Ok(None),
        }
    }
}

#[test]
fn both_added_holds_before_calling_merger_or_parser() {
    let merger = StubMerger::clean("unused");
    let parser = MapParser::new();
    let sides = FileSides {
        path: "src/new.rs",
        base: None,
        current: Some(b"fn a() {}\n"),
        other: Some(b"fn a() {}\n"),
    };

    assert_eq!(
        join_file_default(sides, &merger, &parser).unwrap(),
        JoinOutcome::Held(HoldReason::BothAdded)
    );
    assert_eq!(merger.calls.get(), 0);
    assert_eq!(parser.calls.get(), 0);
}

#[test]
fn delete_vs_modify_holds_and_clean_deletions_delete() {
    let merger = StubMerger::clean("unused");
    let parser = MapParser::new();

    // Current deleted, other modified -> hold.
    let res = join_file_default(
        FileSides {
            path: "src/a.rs",
            base: Some(b"old\n"),
            current: None,
            other: Some(b"new\n"),
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(res, JoinOutcome::Held(HoldReason::DeleteModifyConflict));

    // Other deleted, current modified -> hold.
    let res = join_file_default(
        FileSides {
            path: "src/a.rs",
            base: Some(b"old\n"),
            current: Some(b"new\n"),
            other: None,
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(res, JoinOutcome::Held(HoldReason::DeleteModifyConflict));

    // One side deleted, other untouched -> Deleted.
    for (current, other) in [
        (None, Some(&b"old\n"[..])),
        (Some(&b"old\n"[..]), None),
        (None, None),
    ] {
        let res = join_file_default(
            FileSides {
                path: "src/a.rs",
                base: Some(b"old\n"),
                current,
                other,
            },
            &merger,
            &parser,
        )
        .unwrap();
        assert_eq!(res, JoinOutcome::Deleted);
    }
    assert_eq!(merger.calls.get(), 0);
}

#[test]
fn binary_and_invalid_utf8_and_too_large_hold_pre_merge() {
    let merger = StubMerger::clean("unused");
    let parser = MapParser::new();

    // NUL byte inside probe window.
    let mut with_nul = vec![b'a'; BINARY_PROBE_BYTES - 1];
    with_nul.push(0);
    let res = join_file_default(
        FileSides {
            path: "data.txt",
            base: Some(b"ok"),
            current: Some(&with_nul),
            other: Some(b"ok"),
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(res, JoinOutcome::Held(HoldReason::Binary));

    // Invalid UTF-8.
    let res = join_file_default(
        FileSides {
            path: "data.txt",
            base: Some(b"ok"),
            current: Some(b"ok"),
            other: Some(&[0xff, 0xfe]),
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(res, JoinOutcome::Held(HoldReason::Binary));

    // Oversized input.
    let res = join_file(
        FileSides {
            path: "src/big.rs",
            base: Some(b"123456"),
            current: Some(b"123456"),
            other: Some(b"123456"),
        },
        &merger,
        &parser,
        5,
    )
    .unwrap();
    assert_eq!(res, JoinOutcome::Held(HoldReason::TooLarge));
    assert_eq!(merger.calls.get(), 0);
}

#[test]
fn single_side_fast_paths_skip_merger_and_parser() {
    let merger = StubMerger::clean("unused");
    let parser = MapParser::new();

    // Only current added.
    let res = join_file_default(
        FileSides {
            path: "src/lib.rs",
            base: None,
            current: Some(b"fn cur() {}\n"),
            other: None,
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(
        res,
        JoinOutcome::Joined {
            text: "fn cur() {}\n".to_owned(),
            both_sides: Vec::new(),
        }
    );

    // Only other changed.
    let res = join_file_default(
        FileSides {
            path: "src/lib.rs",
            base: Some(b"fn a() { 1 }\n"),
            current: Some(b"fn a() { 1 }\n"),
            other: Some(b"fn a() { 2 }\n"),
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(
        res,
        JoinOutcome::Joined {
            text: "fn a() { 2 }\n".to_owned(),
            both_sides: Vec::new(),
        }
    );
    assert_eq!(merger.calls.get(), 0);
    assert_eq!(parser.calls.get(), 0);
}

#[test]
fn non_rust_file_joins_without_invoking_symbol_parser() {
    let merger = StubMerger::clean("a = 1\nb = 2\n");
    let parser = MapParser::new();
    let res = join_file_default(
        FileSides {
            path: "Cargo.toml",
            base: Some(b"a = 0\nb = 0\n"),
            current: Some(b"a = 1\nb = 0\n"),
            other: Some(b"a = 0\nb = 2\n"),
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(
        res,
        JoinOutcome::Joined {
            text: "a = 1\nb = 2\n".to_owned(),
            both_sides: Vec::new(),
        }
    );
    assert_eq!(merger.calls.get(), 1);
    assert_eq!(parser.calls.get(), 0);
}

#[test]
fn line_conflict_and_post_merge_oversize_and_binary_hold() {
    let parser = MapParser::new();
    let sides = FileSides {
        path: "notes.md",
        base: Some(b"base"),
        current: Some(b"cur"),
        other: Some(b"oth"),
    };

    assert_eq!(
        join_file_default(sides, &StubMerger::conflict(), &parser).unwrap(),
        JoinOutcome::Held(HoldReason::LineConflict)
    );
    assert_eq!(
        join_file_default(sides, &StubMerger::too_large(), &parser).unwrap(),
        JoinOutcome::Held(HoldReason::TooLarge)
    );
    assert_eq!(
        join_file(sides, &StubMerger::clean("too_long_output"), &parser, 6).unwrap(),
        JoinOutcome::Held(HoldReason::TooLarge)
    );
    assert_eq!(
        join_file_default(
            sides,
            &StubMerger::clean_bytes(vec![b'x', 0, b'y']),
            &parser
        )
        .unwrap(),
        JoinOutcome::Held(HoldReason::Binary)
    );
    assert_eq!(
        join_file_default(sides, &StubMerger::clean_bytes(vec![0xff]), &parser).unwrap(),
        JoinOutcome::Held(HoldReason::Binary)
    );
}

#[test]
fn rust_file_runs_symbol_check_for_clean_marked_mismatch_and_parse_fail() {
    let base = "base";
    let cur = "cur";
    let oth = "oth";
    let joined_ok = "joined_ok";

    let parser = MapParser::new()
        .with_symbols(
            base,
            vec![
                sym("a", SymbolKind::Fn, "a0"),
                sym("b", SymbolKind::Fn, "b0"),
            ],
        )
        .with_symbols(
            cur,
            vec![
                sym("a", SymbolKind::Fn, "a1"),
                sym("b", SymbolKind::Fn, "b0"),
            ],
        )
        .with_symbols(
            oth,
            vec![
                sym("a", SymbolKind::Fn, "a0"),
                sym("b", SymbolKind::Fn, "b1"),
            ],
        )
        .with_symbols(
            joined_ok,
            vec![
                sym("a", SymbolKind::Fn, "a1"),
                sym("b", SymbolKind::Fn, "b1"),
            ],
        );

    let sides = FileSides {
        path: "src/lib.rs",
        base: Some(base.as_bytes()),
        current: Some(cur.as_bytes()),
        other: Some(oth.as_bytes()),
    };
    assert_eq!(
        join_file_default(sides, &StubMerger::clean(joined_ok), &parser).unwrap(),
        JoinOutcome::Joined {
            text: joined_ok.to_owned(),
            both_sides: Vec::new(),
        }
    );

    // Identical edits on both sides skip LineMerger yet still run SymbolParser to mark both_sides.
    let same_merger = StubMerger::clean("unused");
    let same_parser = MapParser::new()
        .with_symbols(base, vec![sym("f", SymbolKind::Fn, "f0")])
        .with_symbols(cur, vec![sym("f", SymbolKind::Fn, "f1")]);
    let same_sides = FileSides {
        path: "src/lib.rs",
        base: Some(base.as_bytes()),
        current: Some(cur.as_bytes()),
        other: Some(cur.as_bytes()),
    };
    assert_eq!(
        join_file_default(same_sides, &same_merger, &same_parser).unwrap(),
        JoinOutcome::Joined {
            text: cur.to_owned(),
            both_sides: vec![MarkedSymbol {
                qualname: "f".to_owned(),
                kind: SymbolKind::Fn,
            }],
        }
    );
    assert_eq!(same_merger.calls.get(), 0);

    // Parse failure on joined side fails closed.
    let bad_parser = MapParser::new()
        .with_symbols(base, vec![sym("a", SymbolKind::Fn, "a0")])
        .with_symbols(cur, vec![sym("a", SymbolKind::Fn, "a1")])
        .with_symbols(oth, vec![sym("a", SymbolKind::Fn, "a2")])
        .with_parse_failure(joined_ok);
    assert_eq!(
        join_file_default(sides, &StubMerger::clean(joined_ok), &bad_parser).unwrap(),
        JoinOutcome::Held(HoldReason::SymbolCheck(SymbolHoldReason::ParseFailed {
            side: JoinSide::Joined,
        }))
    );
}
