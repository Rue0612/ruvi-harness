//! Tests for `find_uses`.

use super::uses::{DEFAULT_USES_DEPTH, MAX_USES_DEPTH, UsesQuery, find_uses};
use crate::cartography::graph::SymbolGraph;
use crate::cartography::graph_tests::{LIB, STORE, build, method_call, reference, symbols};
use crate::cartography::refs::{FileRefs, RefKind};
use crate::cartography::symbol::SymbolKind;

/// `run` calls `save`, `main` calls `run`, and `count` calls a `len` that
/// may be the standard library's. `run` also takes a `Store`.
fn graph() -> SymbolGraph {
    let store = symbols(
        STORE,
        &[
            ("Store", SymbolKind::Struct, "s"),
            ("Store", SymbolKind::Impl, "i"),
            ("Store::save", SymbolKind::Method, "save"),
            ("Store::len", SymbolKind::Method, "len"),
        ],
    );
    let lib = symbols(
        LIB,
        &[
            ("main", SymbolKind::Fn, "main"),
            ("run", SymbolKind::Fn, "run"),
            ("count", SymbolKind::Fn, "count"),
        ],
    );
    let refs = vec![
        reference(0, RefKind::Calls, &["run"]),
        method_call(1, "save"),
        reference(1, RefKind::ReferencesType, &["Store"]),
        method_call(2, "len"),
    ];
    let imports = Vec::new();
    build(&[
        (store, FileRefs::default()),
        (
            lib,
            FileRefs {
                refs,
                imports,
                written: Vec::new(),
            },
        ),
    ])
}

fn uses(qualname: &str, kind: Option<SymbolKind>, depth: u32) -> Option<String> {
    let query = UsesQuery {
        path: STORE,
        qualname,
        kind,
        depth,
    };
    find_uses(&graph(), query)
}

#[test]
fn direct_users_come_with_their_place() {
    let text = uses("Store::save", None, DEFAULT_USES_DEPTH).unwrap();
    assert_eq!(
        text,
        format!("USES Store::save in {STORE}: 1 found, 0 not sure\n{LIB}\n  fn run L1-1\n")
    );
}

#[test]
fn further_steps_are_apart_and_capped() {
    let text = uses("Store::save", None, MAX_USES_DEPTH).unwrap();
    assert_eq!(
        text,
        format!(
            "USES Store::save in {STORE}: 2 found, 0 not sure\n\
             {LIB}\n  fn run L1-1\n2 steps away:\n{LIB}\n  fn main L1-1\n"
        )
    );
    assert_eq!(uses("Store::save", None, u32::MAX).unwrap(), text);
}

#[test]
fn a_guess_is_marked() {
    let text = uses("Store::len", None, DEFAULT_USES_DEPTH).unwrap();
    assert!(text.contains(": 1 found, 1 not sure\n"), "{text}");
    assert!(text.ends_with("  fn count L1-1 ?\n"), "{text}");
}

#[test]
fn a_type_and_its_impl_blocks_are_one_answer() {
    // The reference reaches the `struct` and its `impl`, which was enough
    // to call every user of such a type unsure.
    let text = uses("Store", None, DEFAULT_USES_DEPTH).unwrap();
    assert!(text.contains(": 1 found, 0 not sure\n"), "{text}");
    let only = uses("Store", Some(SymbolKind::Struct), DEFAULT_USES_DEPTH);
    assert_eq!(only.unwrap(), text);
}

#[test]
fn no_users_is_not_proof_and_no_symbol_is_no_answer() {
    let graph = graph();
    let query = UsesQuery {
        path: LIB,
        qualname: "main",
        kind: None,
        depth: DEFAULT_USES_DEPTH,
    };
    let text = find_uses(&graph, query).unwrap();
    assert!(text.contains("none found by name"), "{text}");
    assert_eq!(uses("gone", None, DEFAULT_USES_DEPTH), None);
    assert_eq!(uses("Store::save", Some(SymbolKind::Fn), 1), None);
}
