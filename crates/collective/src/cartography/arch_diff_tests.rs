//! Tests for architectural diff and symbol move detection.

use std::collections::BTreeSet;

use super::arch_diff::{ArchDiff, SymbolDiff, SymbolKey};
use super::graph_tests::{LIB, STORE, build, reference, symbols, tree};
use super::refs::{FileRefs, RefKind};
use super::symbol::SymbolKind;

fn assert_symbol_diff_matches_arch_diff(symbols: &SymbolDiff, arch: &ArchDiff) {
    assert_eq!(symbols.added_symbols, arch.added_symbols);
    assert_eq!(symbols.removed_symbols, arch.removed_symbols);
    assert_eq!(symbols.changed_symbols, arch.changed_symbols);
    assert_eq!(symbols.moved_symbols, arch.moved_symbols);
}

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
    let sym = old.symbol_diff(&new);
    assert_symbol_diff_matches_arch_diff(&sym, &diff);
    let moved: Vec<&str> = diff
        .moved_symbols
        .keys()
        .map(|key| key.qualname.as_str())
        .collect();
    assert_eq!(moved, ["helper", "kept"]);
}

#[test]
fn symbol_diff_matches_arch_diff_on_zero_move_diffs() {
    // Verifies that identical graphs and edits with zero moves produce
    // identical symbol fields from `symbol_diff` and `arch_diff`, and that
    // `SymbolDiff::is_empty` agrees with symbol-only changes.
    let old = build(&tree());
    let empty_sym = old.symbol_diff(&old);
    let empty_arch = old.arch_diff(&old);
    assert!(empty_sym.is_empty());
    assert!(empty_arch.is_empty());
    assert_symbol_diff_matches_arch_diff(&empty_sym, &empty_arch);

    let mut files = tree();
    files[0].0 = symbols(
        LIB,
        &[
            ("run", SymbolKind::Fn, "run-v2"),
            ("Disk", SymbolKind::Struct, "lib-disk"),
            ("helper", SymbolKind::Fn, "helper-v2"),
            ("tests", SymbolKind::Mod, "tests"),
            ("tests::check", SymbolKind::Fn, "check"),
        ],
    );
    let new = build(&files);
    let sym = old.symbol_diff(&new);
    let arch = old.arch_diff(&new);
    assert!(!sym.is_empty());
    assert!(sym.added_symbols.is_empty());
    assert!(sym.removed_symbols.is_empty());
    assert!(sym.moved_symbols.is_empty());
    assert_eq!(sym.changed_symbols.len(), 2);
    assert_symbol_diff_matches_arch_diff(&sym, &arch);
}

#[test]
fn multi_variant_cfg_symbols_handle_changes_and_prevent_ambiguous_moves() {
    // Verifies duplicate `SymbolKey` entries (`cfg` variants):
    // 1. Multiple hashes under one key detect changes when any variant changes.
    // 2. A multi-variant key does not pair as a move and poisons its hashes so
    //    no single-variant symbol with one of those hashes pairs with it.
    use SymbolKind::Fn;
    let none = || FileRefs {
        refs: Vec::new(),
        imports: Vec::new(),
        written: Vec::new(),
    };
    let old = build(&[(
        symbols(
            LIB,
            &[
                ("platform", Fn, "unix-body"),
                ("platform", Fn, "win-body"),
                ("stable_cfg", Fn, "same-a"),
                ("stable_cfg", Fn, "same-b"),
                ("shared_hash_cfg", Fn, "shared-a"),
                ("shared_hash_cfg", Fn, "shared-b"),
            ],
        ),
        none(),
    )]);
    let new = build(&[
        (
            symbols(
                LIB,
                &[
                    ("platform", Fn, "unix-body"),
                    ("platform", Fn, "win-body-v2"),
                    ("stable_cfg", Fn, "same-b"),
                    ("stable_cfg", Fn, "same-a"),
                ],
            ),
            none(),
        ),
        (
            symbols(STORE, &[("shared_hash_cfg", Fn, "shared-a")]),
            none(),
        ),
    ]);
    let sym = old.symbol_diff(&new);
    let arch = old.arch_diff(&new);
    assert_symbol_diff_matches_arch_diff(&sym, &arch);
    let changed: Vec<&str> = sym
        .changed_symbols
        .iter()
        .map(|k| k.qualname.as_str())
        .collect();
    assert_eq!(changed, ["platform"]);
    assert!(sym.moved_symbols.is_empty());
}

#[test]
fn moved_symbols_ignore_contains_edges_and_preserve_method_owners() {
    // Verifies that `EdgeKind::Contains` edges do not block move detection when
    // a symbol moves into a module, co-moved dependencies are matched, and
    // methods still require the same owner.
    use SymbolKind::{Fn, Method, Mod, Struct};
    let calls = |list: &[(u32, &[&str])]| FileRefs {
        refs: list
            .iter()
            .map(|(from, path)| reference(*from, RefKind::Calls, path))
            .collect(),
        imports: Vec::new(),
        written: Vec::new(),
    };
    let old = build(&[(
        symbols(
            LIB,
            &[
                ("caller", Fn, "caller-body"),
                ("callee", Fn, "callee-body"),
                ("Disk", Struct, "disk-def"),
                ("Disk::sync", Method, "sync-body"),
                ("Disk::flush", Method, "flush-body"),
            ],
        ),
        calls(&[(0, &["callee"]), (3, &["callee"])]),
    )]);
    let new = build(&[(
        symbols(
            STORE,
            &[
                ("inner", Mod, "inner-mod"),
                ("inner::caller", Fn, "caller-body"),
                ("inner::callee", Fn, "callee-body"),
                ("Disk", Struct, "disk-def"),
                ("Disk::sync", Method, "sync-body"),
                ("Tape::flush", Method, "flush-body"),
            ],
        ),
        calls(&[(1, &["callee"]), (4, &["inner", "callee"])]),
    )]);
    let sym = old.symbol_diff(&new);
    let arch = old.arch_diff(&new);
    assert_symbol_diff_matches_arch_diff(&sym, &arch);
    let moved: Vec<(&str, &str)> = sym
        .moved_symbols
        .iter()
        .map(|(n, o)| (n.qualname.as_str(), o.qualname.as_str()))
        .collect();
    assert_eq!(
        moved,
        [
            ("Disk", "Disk"),
            ("Disk::sync", "Disk::sync"),
            ("inner::callee", "callee"),
            ("inner::caller", "caller"),
        ]
    );
}
