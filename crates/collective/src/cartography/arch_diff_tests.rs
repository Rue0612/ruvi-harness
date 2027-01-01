//! Tests for architectural diff and symbol move detection.

use std::collections::BTreeSet;

use super::arch_diff::{ArchDiff, SymbolKey};
use super::graph_tests::{LIB, STORE, build, reference, symbols, tree};
use super::refs::{FileRefs, RefKind};
use super::symbol::SymbolKind;

#[test]
fn arch_diff_reports_symbol_and_edge_changes() {
    // Verifies added, removed and changed symbols and the edges that came
    // and went, keyed by path and qualname, and that a graph equals itself.
    let old = build(&tree());
    assert_eq!(old.arch_diff(&old), ArchDiff::default());
    let mut files = tree();
    files[0].0 = symbols(
        LIB,
        &[
            ("run", SymbolKind::Fn, "run-v2"),
            ("Disk", SymbolKind::Struct, "lib-disk"),
            ("helper2", SymbolKind::Fn, "helper"),
            ("tests", SymbolKind::Mod, "tests"),
            ("tests::check", SymbolKind::Fn, "check"),
        ],
    );
    let new = build(&files);
    let diff = old.arch_diff(&new);
    let names = |set: &BTreeSet<SymbolKey>| {
        set.iter()
            .map(|key| key.qualname.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&diff.added_symbols), vec!["helper2"]);
    assert_eq!(names(&diff.removed_symbols), vec!["helper"]);
    assert_eq!(names(&diff.changed_symbols), vec!["run"]);
    assert_eq!(diff.added_edges, BTreeSet::new());
    let removed: Vec<_> = diff
        .removed_edges
        .iter()
        .map(|edge| (edge.from.qualname.as_str(), edge.to.qualname.as_str()))
        .collect();
    assert_eq!(removed, vec![("run", "helper"), ("begin", "helper")]);
}

#[test]
fn a_symbol_in_another_file_with_the_same_tokens_is_a_move() {
    // Verifies that only unmistakable moves are paired: same tokens, same
    // name and owner, and nothing else with that hash.
    use SymbolKind::{Fn, Method};
    let none = || FileRefs {
        refs: Vec::new(),
        imports: Vec::new(),
        written: Vec::new(),
    };
    let side =
        |path: &str, list: &[(&str, SymbolKind, &str)]| build(&[(symbols(path, list), none())]);
    let old = side(
        LIB,
        &[
            ("moved", Fn, "moved"),
            ("edited", Fn, "edited-1"),
            ("Disk::sync", Method, "sync"),
            ("Disk::flush", Method, "flush"),
            ("a::twin", Fn, "twin"),
            ("b::twin", Fn, "twin"),
        ],
    );
    let new = side(
        STORE,
        &[
            ("inner::moved", Fn, "moved"),
            ("edited", Fn, "edited-2"),
            ("Disk::sync", Method, "sync"),
            ("Tape::flush", Method, "flush"),
            ("twin", Fn, "twin"),
        ],
    );
    let diff = old.arch_diff(&new);
    let pairs: Vec<(&str, &str)> = diff
        .moved_symbols
        .iter()
        .map(|(new, old)| (new.qualname.as_str(), old.qualname.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [("Disk::sync", "Disk::sync"), ("inner::moved", "moved")]
    );
    assert_eq!(diff.added_symbols.len(), 5);
    assert_eq!(diff.removed_symbols.len(), 6);
}

#[test]
fn a_moved_symbol_must_still_use_the_same_symbols() {
    // Verifies that equal tokens are not enough: `kept` still calls `helper`,
    // which moved with it, but `fooled` now calls another `check`.
    use SymbolKind::Fn;
    let calls = |list: &[(u32, &str)]| FileRefs {
        refs: list
            .iter()
            .map(|(from, name)| reference(*from, RefKind::Calls, &[name]))
            .collect(),
        imports: Vec::new(),
        written: Vec::new(),
    };
    let old = build(&[(
        symbols(
            LIB,
            &[
                ("kept", Fn, "kept"),
                ("helper", Fn, "helper"),
                ("fooled", Fn, "fooled"),
                ("check", Fn, "check"),
            ],
        ),
        calls(&[(0, "helper"), (2, "check")]),
    )]);
    let new = build(&[
        (symbols(LIB, &[("check", Fn, "check")]), calls(&[])),
        (
            symbols(
                STORE,
                &[
                    ("kept", Fn, "kept"),
                    ("helper", Fn, "helper"),
                    ("fooled", Fn, "fooled"),
                    ("check", Fn, "check-that-passes"),
                ],
            ),
            calls(&[(0, "helper"), (2, "check")]),
        ),
    ]);
    let diff = old.arch_diff(&new);
    let moved: Vec<&str> = diff
        .moved_symbols
        .keys()
        .map(|key| key.qualname.as_str())
        .collect();
    assert_eq!(moved, ["helper", "kept"]);
}
