//! Tests for the symbol graph, blast radius and architectural diff.

use std::collections::BTreeSet;

use super::arch_diff::{ArchDiff, SymbolKey};
use super::ast1::Ast1Hasher;
use super::blast::{DEFAULT_BLAST_DEPTH, MAX_BLAST_DEPTH};
use super::graph::*;
use super::names::CrateNames;
use super::refs::{FileRefs, Import, RefKind, SymbolRef};
use super::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use crate::memory::anchor::TaggedHash;

fn hash(body: &str) -> TaggedHash {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(body).unwrap();
    hasher.finish().unwrap()
}

/// A file of `(qualname, kind, body)` symbols.
fn symbols(path: &str, list: &[(&str, SymbolKind, &str)]) -> FileSymbols {
    let records = list
        .iter()
        .map(|(qualname, kind, body)| SymbolRecord {
            qualname: (*qualname).to_owned(),
            kind: *kind,
            hash: hash(body),
            lines: LineSpan { start: 1, end: 1 },
        })
        .collect();
    FileSymbols::new(path.to_owned(), records).unwrap()
}

fn reference(from: u32, kind: RefKind, path: &[&str]) -> SymbolRef {
    SymbolRef {
        from,
        kind,
        path: path.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn import(scope: &str, alias: &str, path: &[&str]) -> Import {
    Import {
        scope: scope.to_owned(),
        alias: alias.to_owned(),
        path: path.iter().map(|s| (*s).to_owned()).collect(),
    }
}

/// Target qualnames of `from`'s edges of `kind`, with their ambiguity.
fn targets(graph: &SymbolGraph, from: NodeId, kind: EdgeKind) -> Vec<(String, bool)> {
    let mut found: Vec<(String, bool)> = graph
        .edges()
        .iter()
        .filter(|edge| edge.from == from && edge.kind == kind)
        .map(|edge| {
            let (file, symbol) = graph.symbol(edge.to).unwrap();
            (format!("{}:{}", file.path, symbol.qualname), edge.ambiguous)
        })
        .collect();
    found.sort();
    found
}

fn node(graph: &SymbolGraph, path: &str, qualname: &str) -> NodeId {
    graph.find(path, qualname)[0]
}

const LIB: &str = "crates/app/src/lib.rs";
const STORE: &str = "crates/app/src/store.rs";
const OTHER: &str = "crates/other/src/lib.rs";

/// A two-crate tree: `app` (lib and store) and `other`.
fn tree() -> Vec<(FileSymbols, FileRefs)> {
    let lib = symbols(
        LIB,
        &[
            ("run", SymbolKind::Fn, "run"),
            ("Disk", SymbolKind::Struct, "lib-disk"),
            ("helper", SymbolKind::Fn, "helper"),
            ("tests", SymbolKind::Mod, "tests"),
            ("tests::check", SymbolKind::Fn, "check"),
        ],
    );
    let lib_refs = FileRefs {
        refs: vec![
            reference(0, RefKind::Calls, &["save"]),
            reference(0, RefKind::Calls, &["helper"]),
            reference(0, RefKind::Calls, &["println"]),
            reference(0, RefKind::ReferencesType, &["Store"]),
            reference(4, RefKind::Calls, &["run"]),
            reference(4, RefKind::Calls, &["open"]),
        ],
        imports: vec![
            import("", "save", &["crate", "store", "save"]),
            import("", "Store", &["other", "Store"]),
            import("tests", "", &["crate", "store"]),
        ],
    };
    let store = symbols(
        STORE,
        &[
            ("save", SymbolKind::Fn, "save"),
            ("open", SymbolKind::Fn, "open"),
            ("Disk", SymbolKind::Struct, "store-disk"),
            ("Disk", SymbolKind::Impl, "impl-disk"),
            ("Disk::flush", SymbolKind::Method, "flush"),
            ("Disk::sync", SymbolKind::Method, "sync"),
        ],
    );
    let store_refs = FileRefs {
        refs: vec![
            reference(0, RefKind::ReferencesType, &["Disk"]),
            reference(5, RefKind::Calls, &["Self", "flush"]),
            reference(1, RefKind::Calls, &["crate", "helper"]),
        ],
        imports: Vec::new(),
    };
    let other = symbols(
        OTHER,
        &[
            ("Store", SymbolKind::Trait, "store"),
            ("Disk", SymbolKind::Struct, "other-disk"),
            ("touch", SymbolKind::Fn, "touch"),
        ],
    );
    let other_refs = FileRefs {
        refs: vec![reference(2, RefKind::ReferencesType, &["Disk"])],
        imports: Vec::new(),
    };
    vec![(lib, lib_refs), (store, store_refs), (other, other_refs)]
}

fn build(files: &[(FileSymbols, FileRefs)]) -> SymbolGraph {
    let inputs: Vec<FileInput<'_>> = files.iter().map(|(s, r)| (s, r)).collect();
    SymbolGraph::build(&inputs)
}

#[test]
fn names_resolve_in_file_then_imports_then_crate() {
    // Verifies the order: same file, then a named import, then a glob
    // import in the caller's scope, then the crate; and that `crate::` and
    // `Self::` paths land on the right symbol.
    let graph = build(&tree());
    let run = node(&graph, LIB, "run");
    let calls = targets(&graph, run, EdgeKind::Calls);
    assert_eq!(
        calls,
        vec![
            (format!("{LIB}:helper"), false),
            (format!("{STORE}:save"), false),
        ]
    );
    assert_eq!(
        targets(&graph, run, EdgeKind::ReferencesType),
        vec![(format!("{OTHER}:Store"), false)]
    );
    let check = node(&graph, LIB, "tests::check");
    assert_eq!(
        targets(&graph, check, EdgeKind::Calls),
        vec![
            (format!("{LIB}:run"), false),
            (format!("{STORE}:open"), false),
        ]
    );
    let sync = node(&graph, STORE, "Disk::sync");
    assert_eq!(
        targets(&graph, sync, EdgeKind::Calls),
        vec![(format!("{STORE}:Disk::flush"), false)]
    );
    let open = node(&graph, STORE, "open");
    assert_eq!(
        targets(&graph, open, EdgeKind::Calls),
        vec![(format!("{LIB}:helper"), false)]
    );
}

#[test]
fn several_candidates_are_ambiguous_and_missing_ones_counted() {
    // Verifies a name with two same-file targets keeps both, marked
    // ambiguous; a crate-wide match prefers the source's crate; and a name
    // outside the tree is counted, not dropped.
    let graph = build(&tree());
    let save = node(&graph, STORE, "save");
    assert_eq!(
        targets(&graph, save, EdgeKind::ReferencesType),
        vec![
            (format!("{STORE}:Disk"), true),
            (format!("{STORE}:Disk"), true)
        ]
    );
    let touch = node(&graph, OTHER, "touch");
    assert_eq!(
        targets(&graph, touch, EdgeKind::ReferencesType),
        vec![(format!("{OTHER}:Disk"), false)]
    );
    let coverage = graph.coverage();
    assert_eq!(coverage.unresolved, 1, "println");
    assert_eq!(coverage.ambiguous, 1);
    assert_eq!(coverage.resolved, 8);
}

#[test]
fn nesting_gives_contains_edges() {
    // Verifies a qualname's parent contains it, from every symbol with the
    // parent's qualname (the struct and its impl).
    let graph = build(&tree());
    let flush = node(&graph, STORE, "Disk::flush");
    let containers: Vec<_> = graph
        .incoming(flush)
        .filter(|edge| edge.kind == EdgeKind::Contains)
        .map(|edge| graph.symbol(edge.from).unwrap().1.kind)
        .collect();
    assert_eq!(containers.len(), 2);
    assert!(containers.contains(&SymbolKind::Struct));
    assert!(containers.contains(&SymbolKind::Impl));
}

#[test]
fn blast_radius_follows_users_within_depth() {
    // Verifies reverse reachability: `helper`'s callers (`run`, `open`) at
    // one hop, `run`'s caller (`tests::check`) and `open`'s caller at two,
    // the change itself excluded, and the depth bound respected.
    let graph = build(&tree());
    let helper = node(&graph, LIB, "helper");
    let radius = graph.blast_radius(&[helper], DEFAULT_BLAST_DEPTH);
    let named: Vec<(String, u32)> = radius
        .affected
        .iter()
        .map(|(node, hops)| (graph.symbol(*node).unwrap().1.qualname.clone(), *hops))
        .collect();
    assert_eq!(
        named,
        vec![
            ("run".to_owned(), 1),
            ("tests::check".to_owned(), 2),
            ("open".to_owned(), 1),
        ]
    );
    assert_eq!(radius.uncertain, 0);
    assert_eq!(radius.coverage, graph.coverage());
    let one = graph.blast_radius(&[helper], 1);
    assert_eq!(one.affected.len(), 2);
    assert_eq!(
        graph.blast_radius(&[helper], u32::MAX),
        graph.blast_radius(&[helper], MAX_BLAST_DEPTH)
    );
}

#[test]
fn ambiguous_edges_make_users_uncertain() {
    // Verifies a user reached only through an ambiguous edge, and everything
    // reached through it, is counted as uncertain, and that contains edges
    // are not followed (no method of `Disk` is affected).
    let graph = build(&tree());
    let disk_struct = graph
        .find(STORE, "Disk")
        .into_iter()
        .find(|node| graph.symbol(*node).unwrap().1.kind == SymbolKind::Struct)
        .unwrap();
    let radius = graph.blast_radius(&[disk_struct], DEFAULT_BLAST_DEPTH);
    let named: Vec<String> = radius
        .affected
        .keys()
        .map(|node| graph.symbol(*node).unwrap().1.qualname.clone())
        .collect();
    assert_eq!(named, vec!["run", "tests::check", "save"]);
    assert_eq!(radius.uncertain, 3);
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
    assert_eq!(removed, vec![("run", "helper"), ("open", "helper")]);
}

#[test]
fn called_from_follows_calls_and_marks_ambiguous_chains() {
    // Verifies forward reachability: chains of calls count, types do not,
    // and a certain chain wins over an ambiguous one to the same symbol.
    let files = [(
        symbols(
            LIB,
            &[
                ("tests::check", SymbolKind::Fn, "check"),
                ("run", SymbolKind::Fn, "run"),
                ("leaf", SymbolKind::Fn, "leaf"),
                ("Disk", SymbolKind::Struct, "disk"),
                ("A::twin", SymbolKind::Method, "a"),
                ("B::twin", SymbolKind::Method, "b"),
                ("deep", SymbolKind::Fn, "deep"),
                ("alone", SymbolKind::Fn, "alone"),
            ],
        ),
        FileRefs {
            refs: vec![
                reference(0, RefKind::Calls, &["run"]),
                reference(0, RefKind::Calls, &["twin"]),
                reference(0, RefKind::ReferencesType, &["Disk"]),
                reference(1, RefKind::Calls, &["leaf"]),
                reference(4, RefKind::Calls, &["deep"]),
                reference(4, RefKind::Calls, &["leaf"]),
            ],
            imports: Vec::new(),
        },
    )];
    let graph = build(&files);
    let reached = graph.called_from(&[node(&graph, LIB, "tests::check")]);
    let of = |name| reached.get(&node(&graph, LIB, name)).copied();
    assert_eq!(of("tests::check"), Some(true));
    assert_eq!(of("run"), Some(true));
    assert_eq!(of("leaf"), Some(true));
    assert_eq!(of("A::twin"), Some(false));
    assert_eq!(of("deep"), Some(false));
    assert_eq!(of("Disk"), None);
    assert_eq!(of("alone"), None);
    assert_eq!(graph.nodes().count(), 8);
}

#[test]
fn a_symbol_in_another_file_with_the_same_tokens_is_a_move() {
    // Verifies that only unmistakable moves are paired: same tokens, same
    // name and owner, and nothing else with that hash.
    use SymbolKind::{Fn, Method};
    let none = || FileRefs {
        refs: Vec::new(),
        imports: Vec::new(),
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

#[test]
fn a_test_reaches_the_crate_at_the_repository_root() {
    // Verifies `use calc::average` in `tests/` finds `src/lib.rs`, which
    // only the manifest's name can tell; and that `text.parse()` is not a
    // call to a module named `parse`.
    const ROOT_LIB: &str = "src/lib.rs";
    const ROOT_TESTS: &str = "tests/sums.rs";
    let files = [
        (
            symbols(
                ROOT_LIB,
                &[
                    ("parse", SymbolKind::Mod, "parse"),
                    ("average", SymbolKind::Fn, "average"),
                ],
            ),
            FileRefs {
                refs: vec![reference(1, RefKind::Calls, &["parse"])],
                imports: Vec::new(),
            },
        ),
        (
            symbols(ROOT_TESTS, &[("averages", SymbolKind::Fn, "averages")]),
            FileRefs {
                refs: vec![reference(0, RefKind::Calls, &["average"])],
                imports: vec![import("", "average", &["calc", "average"])],
            },
        ),
    ];
    let inputs: Vec<FileInput<'_>> = files.iter().map(|(s, r)| (s, r)).collect();
    let crates = CrateNames::from([(String::new(), "calc".to_owned())]);
    let graph = SymbolGraph::build_with_crates(&inputs, &crates);
    let averages = node(&graph, ROOT_TESTS, "averages");
    assert_eq!(
        targets(&graph, averages, EdgeKind::Calls),
        vec![(format!("{ROOT_LIB}:average"), false)]
    );
    let average = node(&graph, ROOT_LIB, "average");
    assert!(targets(&graph, average, EdgeKind::Calls).is_empty());
}
