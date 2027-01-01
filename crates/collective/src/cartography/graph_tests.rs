//! Tests for the symbol graph, blast radius and architectural diff.

use super::ambient::Ambient;
use super::ast1::Ast1Hasher;
use super::blast::{DEFAULT_BLAST_DEPTH, MAX_BLAST_DEPTH};
use super::graph::*;
use super::names::CrateNames;
use super::refs::{FileRefs, Import, RefKind, SymbolRef};
use super::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use super::written::Receiver;
use crate::memory::anchor::TaggedHash;

#[path = "graph_index_tests.rs"]
mod index_parity;

pub(super) fn hash(body: &str) -> TaggedHash {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(body).unwrap();
    hasher.finish().unwrap()
}

/// A file of `(qualname, kind, body)` symbols.
pub(crate) fn symbols(path: &str, list: &[(&str, SymbolKind, &str)]) -> FileSymbols {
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

pub(crate) fn reference(from: u32, kind: RefKind, path: &[&str]) -> SymbolRef {
    SymbolRef {
        from,
        kind,
        path: path.iter().map(|s| (*s).to_owned()).collect(),
        on: None,
    }
}

/// A call of the method `name` on a value whose type nothing says.
pub(crate) fn method_call(from: u32, name: &str) -> SymbolRef {
    SymbolRef {
        on: Some(Receiver::default()),
        ..reference(from, RefKind::Calls, &[name])
    }
}

pub(super) fn import(scope: &str, alias: &str, path: &[&str]) -> Import {
    Import {
        scope: scope.to_owned(),
        alias: alias.to_owned(),
        path: path.iter().map(|s| (*s).to_owned()).collect(),
    }
}

/// Target qualnames of `from`'s edges of `kind`, with their ambiguity.
pub(super) fn targets(graph: &SymbolGraph, from: NodeId, kind: EdgeKind) -> Vec<(String, bool)> {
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

pub(super) fn node(graph: &SymbolGraph, path: &str, qualname: &str) -> NodeId {
    graph.find(path, qualname)[0]
}

pub(crate) const LIB: &str = "crates/app/src/lib.rs";
pub(crate) const STORE: &str = "crates/app/src/store.rs";
const OTHER: &str = "crates/other/src/lib.rs";

/// A two-crate tree: `app` (lib and store) and `other`.
pub(super) fn tree() -> Vec<(FileSymbols, FileRefs)> {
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
            reference(4, RefKind::Calls, &["begin"]),
        ],
        imports: vec![
            import("", "save", &["crate", "store", "save"]),
            import("", "Store", &["other", "Store"]),
            import("tests", "", &["crate", "store"]),
        ],
        written: Vec::new(),
    };
    let store = symbols(
        STORE,
        &[
            ("save", SymbolKind::Fn, "save"),
            ("begin", SymbolKind::Fn, "begin"),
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
        written: Vec::new(),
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
        written: Vec::new(),
    };
    vec![(lib, lib_refs), (store, store_refs), (other, other_refs)]
}

pub(crate) fn build(files: &[(FileSymbols, FileRefs)]) -> SymbolGraph {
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
            (format!("{STORE}:begin"), false),
        ]
    );
    let sync = node(&graph, STORE, "Disk::sync");
    assert_eq!(
        targets(&graph, sync, EdgeKind::Calls),
        vec![(format!("{STORE}:Disk::flush"), false)]
    );
    let begin = node(&graph, STORE, "begin");
    assert_eq!(
        targets(&graph, begin, EdgeKind::Calls),
        vec![(format!("{LIB}:helper"), false)]
    );
}

/// [`tree`], where the store has two types named `Disk`, as `cfg` variants
/// do, instead of one and its `impl`.
fn tree_with_two_disks() -> Vec<(FileSymbols, FileRefs)> {
    let mut files = tree();
    let mut records = files[1].0.symbols().to_vec();
    for record in &mut records {
        if record.kind == SymbolKind::Impl {
            record.kind = SymbolKind::Struct;
        }
    }
    files[1].0 = FileSymbols::new(STORE.to_owned(), records).unwrap();
    files
}

#[test]
fn a_type_with_an_impl_block_is_one_target() {
    // `Disk` names the type and its `impl` in the store. Both links stay,
    // and neither is a guess: there is no other `Disk` it may be.
    let graph = build(&tree());
    let save = node(&graph, STORE, "save");
    assert_eq!(
        targets(&graph, save, EdgeKind::ReferencesType),
        vec![
            (format!("{STORE}:Disk"), false),
            (format!("{STORE}:Disk"), false)
        ]
    );
    assert_eq!(graph.coverage().ambiguous, 0);
}

#[test]
fn several_candidates_are_ambiguous_and_missing_ones_counted() {
    // Verifies a name with two same-file targets keeps both, marked
    // ambiguous; a crate-wide match prefers the source's crate; and a name
    // outside the tree is counted, not dropped.
    let graph = build(&tree_with_two_disks());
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
    // Verifies reverse reachability: `helper`'s callers (`run`, `begin`) at
    // one hop, `run`'s caller (`tests::check`) and `begin`'s caller at two,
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
            ("begin".to_owned(), 1),
        ]
    );
    assert!(radius.uncertain.is_empty());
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
    let graph = build(&tree_with_two_disks());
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
    assert_eq!(radius.uncertain.len(), 3);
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
                method_call(0, "twin"),
                reference(0, RefKind::ReferencesType, &["Disk"]),
                reference(1, RefKind::Calls, &["leaf"]),
                reference(4, RefKind::Calls, &["deep"]),
                reference(4, RefKind::Calls, &["leaf"]),
            ],
            imports: Vec::new(),
            written: Vec::new(),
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
                written: Vec::new(),
            },
        ),
        (
            symbols(ROOT_TESTS, &[("averages", SymbolKind::Fn, "averages")]),
            FileRefs {
                refs: vec![reference(0, RefKind::Calls, &["average"])],
                imports: vec![import("", "average", &["calc", "average"])],
                written: Vec::new(),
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
    assert_eq!(targets(&graph, average, EdgeKind::Calls), vec![]);
}

#[test]
fn synthetic_multi_crate_ubiquitous_new_stress() {
    // Constructs a synthetic multi-crate graph with hundreds of `new` symbols
    // and verifies exact resolution, crate precedence, and ambient detection.
    const CRATES: usize = 20;
    const FILES_PER_CRATE: usize = 10;
    const TYPES_PER_FILE: usize = 3;
    const FOCUS_DEFS: &str = "crates/focus/src/defs.rs";
    const FOCUS_CALL: &str = "crates/focus/src/call.rs";
    let body_hash = hash("synthetic");
    let mut files = Vec::with_capacity(CRATES * FILES_PER_CRATE + 2);

    for krate in 0..CRATES {
        for file_idx in 0..FILES_PER_CRATE {
            let path = format!("crates/krate_{krate}/src/m_{file_idx}.rs");
            let mut syms = Vec::with_capacity(TYPES_PER_FILE * 2);
            let mut refs = Vec::new();
            for s in 0..TYPES_PER_FILE {
                let ty = format!("Item_{krate}_{file_idx}_{s}");
                syms.push(SymbolRecord {
                    qualname: ty.clone(),
                    kind: SymbolKind::Struct,
                    hash: body_hash.clone(),
                    lines: LineSpan { start: 1, end: 1 },
                });
                syms.push(SymbolRecord {
                    qualname: format!("{ty}::new"),
                    kind: SymbolKind::Method,
                    hash: body_hash.clone(),
                    lines: LineSpan { start: 2, end: 2 },
                });
                let method_idx = u32::try_from(syms.len() - 1).unwrap();
                refs.push(reference(method_idx, RefKind::Calls, &["Self", "new"]));
                refs.push(reference(
                    method_idx,
                    RefKind::Calls,
                    &["std", "process", "Command", "new"],
                ));
            }
            files.push((
                FileSymbols::new(path, syms).unwrap(),
                FileRefs {
                    refs,
                    imports: Vec::new(),
                    written: Vec::new(),
                },
            ));
        }
    }

    files.push((
        symbols(
            FOCUS_DEFS,
            &[
                ("OnlyA::new", SymbolKind::Method, "oa"),
                ("OnlyB::new", SymbolKind::Method, "ob"),
            ],
        ),
        FileRefs::default(),
    ));
    files.push((
        symbols(FOCUS_CALL, &[("entry", SymbolKind::Fn, "entry")]),
        FileRefs {
            refs: vec![method_call(0, "new")],
            imports: Vec::new(),
            written: Vec::new(),
        },
    ));

    let graph = build(&files);
    let entry = node(&graph, FOCUS_CALL, "entry");
    assert_eq!(
        targets(&graph, entry, EdgeKind::Calls),
        vec![
            (format!("{FOCUS_DEFS}:OnlyA::new"), true),
            (format!("{FOCUS_DEFS}:OnlyB::new"), true),
        ]
    );
    let total_methods = CRATES * FILES_PER_CRATE * TYPES_PER_FILE;
    assert_eq!(
        graph.coverage(),
        Coverage {
            resolved: total_methods,
            ambiguous: 1,
            unresolved: total_methods,
        }
    );
    let sample_method = node(&graph, "crates/krate_0/src/m_0.rs", "Item_0_0_0::new");
    assert_eq!(
        graph.ambient(sample_method).collect::<Vec<_>>(),
        vec![Ambient::Process]
    );
}
