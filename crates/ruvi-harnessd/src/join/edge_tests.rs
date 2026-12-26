use std::cell::Cell;
use std::collections::HashMap;

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};

use super::{
    FileSides, HoldReason, JoinError, JoinOutcome, LineMergeOutcome, LineMerger, SymbolParser,
    join_file_default,
};

struct CountingMerger {
    outcome: LineMergeOutcome,
    calls: Cell<usize>,
}

impl CountingMerger {
    fn clean(bytes: Vec<u8>) -> Self {
        Self {
            outcome: LineMergeOutcome::Clean(bytes),
            calls: Cell::new(0),
        }
    }
}

impl LineMerger for CountingMerger {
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

struct CountingParser {
    entries: HashMap<Vec<u8>, Vec<SymbolRecord>>,
    calls: Cell<usize>,
}

impl CountingParser {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            calls: Cell::new(0),
        }
    }

    fn with_symbols(mut self, text: &str, records: Vec<SymbolRecord>) -> Self {
        self.entries.insert(text.as_bytes().to_vec(), records);
        self
    }
}

impl SymbolParser for CountingParser {
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError> {
        self.calls.set(self.calls.get() + 1);
        match self.entries.get(bytes) {
            Some(records) => Ok(Some(
                FileSymbols::new(path.to_owned(), records.clone()).unwrap(),
            )),
            None => Ok(None),
        }
    }
}

fn sym(qualname: &str, tag: &str) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(tag).unwrap();
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind: SymbolKind::Fn,
        hash: hasher.finish().unwrap(),
        lines: LineSpan { start: 1, end: 1 },
    }
}

#[test]
fn invalid_paths_fail_fast_across_all_branches_with_zero_calls() {
    type SideTriple<'a> = (Option<&'a [u8]>, Option<&'a [u8]>, Option<&'a [u8]>);

    let invalid_paths = [
        "",
        "/etc/passwd",
        "../escape.rs",
        "dir\\file.rs",
        "a\0b.rs",
        "../notes.md",
    ];
    let cases: &[SideTriple<'_>] = &[
        // Both absent
        (None, None, None),
        // Both added
        (None, Some(b"fn a() {}\n"), Some(b"fn b() {}\n")),
        // Single-side add
        (None, Some(b"fn a() {}\n"), None),
        // Single-side edit
        (
            Some(b"fn a() {}\n"),
            Some(b"fn b() {}\n"),
            Some(b"fn a() {}\n"),
        ),
        // Clean deletion
        (Some(b"fn a() {}\n"), None, Some(b"fn a() {}\n")),
        // Delete vs modify
        (Some(b"fn a() {}\n"), None, Some(b"fn b() {}\n")),
        // 3-way edit (both `.rs` and non-`.rs`)
        (Some(b"base\n"), Some(b"cur\n"), Some(b"oth\n")),
    ];

    for path in invalid_paths {
        for &(base, current, other) in cases {
            let merger = CountingMerger::clean(b"merged\n".to_vec());
            let parser = CountingParser::new();
            let err = join_file_default(
                FileSides {
                    path,
                    base,
                    current,
                    other,
                },
                &merger,
                &parser,
            )
            .unwrap_err();
            assert!(
                matches!(err, JoinError::InvalidPath(_)),
                "path {path:?} should fail with InvalidPath, got {err:?}"
            );
            assert_eq!(merger.calls.get(), 0, "merger must not run for {path:?}");
            assert_eq!(parser.calls.get(), 0, "parser must not run for {path:?}");
        }
    }
}

#[test]
fn leading_dash_relative_path_is_accepted_and_joins_cleanly() {
    let merger = CountingMerger::clean(b"merged".to_vec());
    let parser = CountingParser::new()
        .with_symbols("base", vec![sym("a", "a0"), sym("b", "b0")])
        .with_symbols("cur", vec![sym("a", "a1"), sym("b", "b0")])
        .with_symbols("oth", vec![sym("a", "a0"), sym("b", "b1")])
        .with_symbols("merged", vec![sym("a", "a1"), sym("b", "b1")]);

    // Single-side add with leading `-`.
    let added = join_file_default(
        FileSides {
            path: "-leading.rs",
            base: None,
            current: Some(b"fn f() {}\n"),
            other: None,
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(
        added,
        JoinOutcome::Joined {
            text: "fn f() {}\n".to_owned(),
            both_sides: Vec::new(),
        }
    );

    // 3-way `.rs` join with leading `-`.
    let joined = join_file_default(
        FileSides {
            path: "-leading.rs",
            base: Some(b"base"),
            current: Some(b"cur"),
            other: Some(b"oth"),
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(
        joined,
        JoinOutcome::Joined {
            text: "merged".to_owned(),
            both_sides: Vec::new(),
        }
    );
    assert_eq!(merger.calls.get(), 1);
    assert_eq!(parser.calls.get(), 4);
}

#[test]
fn nul_byte_at_offset_8500_holds_as_binary_pre_and_post_merge() {
    let mut with_late_nul = vec![b'a'; 8500];
    with_late_nul.push(0);
    with_late_nul.extend_from_slice(b"tail\n");

    let merger = CountingMerger::clean(b"unused\n".to_vec());
    let parser = CountingParser::new();

    // Pre-merge NUL at offset 8500 -> Held(Binary), 0 merger calls.
    let pre = join_file_default(
        FileSides {
            path: "notes.txt",
            base: Some(b"base\n"),
            current: Some(&with_late_nul),
            other: Some(b"other\n"),
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(pre, JoinOutcome::Held(HoldReason::Binary));
    assert_eq!(merger.calls.get(), 0);

    // Post-merge NUL at offset 8500 -> Held(Binary).
    let post_merger = CountingMerger::clean(with_late_nul);
    let post = join_file_default(
        FileSides {
            path: "notes.txt",
            base: Some(b"base\n"),
            current: Some(b"cur\n"),
            other: Some(b"oth\n"),
        },
        &post_merger,
        &parser,
    )
    .unwrap();
    assert_eq!(post, JoinOutcome::Held(HoldReason::Binary));
    assert_eq!(post_merger.calls.get(), 1);
}
