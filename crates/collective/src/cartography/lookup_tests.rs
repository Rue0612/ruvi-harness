//! Tests for how sure a link is.

use super::graph::{Coverage, EdgeKind, SymbolGraph};
use super::graph_tests::{
    LIB, STORE, build, import, method_call, node, reference, symbols, targets,
};
use super::refs::{FileRefs, Import, RefKind, SymbolRef};
use super::symbol::SymbolKind;

/// `caller` in one file with `refs` and `imports`, and in another file a
/// type and a function that have the names of standard methods.
fn graph(refs: Vec<SymbolRef>, imports: Vec<Import>) -> SymbolGraph {
    let lib = symbols(
        LIB,
        &[
            ("caller", SymbolKind::Fn, "caller"),
            ("replace", SymbolKind::Fn, "replace"),
            ("Local::push", SymbolKind::Method, "push"),
            ("Local::add", SymbolKind::Method, "add"),
        ],
    );
    let store = symbols(
        STORE,
        &[
            ("Store::len", SymbolKind::Method, "len"),
            ("Store::save", SymbolKind::Method, "save"),
            ("join", SymbolKind::Fn, "join"),
        ],
    );
    build(&[
        (
            lib,
            FileRefs {
                refs,
                imports,
                written: Vec::new(),
            },
        ),
        (store, FileRefs::default()),
    ])
}

/// What `caller` calls, and whether each link is only a guess.
fn calls(path: &[&str], imports: Vec<Import>) -> (Vec<(String, bool)>, Coverage) {
    calls_by(reference(0, RefKind::Calls, path), imports)
}

/// What `caller` calls with `call`, and whether each link is only a guess.
fn calls_by(call: SymbolRef, imports: Vec<Import>) -> (Vec<(String, bool)>, Coverage) {
    let graph = graph(vec![call], imports);
    let caller = node(&graph, LIB, "caller");
    (targets(&graph, caller, EdgeKind::Calls), graph.coverage())
}

#[test]
fn a_method_that_std_has_too_is_only_a_guess() {
    // `items.len()` on a `Vec` was a certain call to `Store::len`, the only
    // `len` of the tree. The link stays, but nothing takes it for a fact.
    let (found, coverage) = calls_by(method_call(0, "len"), Vec::new());
    assert_eq!(found, vec![(format!("{STORE}:Store::len"), true)]);
    assert_eq!((coverage.resolved, coverage.ambiguous), (0, 1));
    // The same for a method of the caller's own file.
    let (found, _) = calls_by(method_call(0, "push"), Vec::new());
    assert_eq!(found, vec![(format!("{LIB}:Local::push"), true)]);
}

#[test]
fn a_name_of_the_tree_alone_is_certain() {
    let (found, coverage) = calls_by(method_call(0, "save"), Vec::new());
    assert_eq!(found, vec![(format!("{STORE}:Store::save"), false)]);
    assert_eq!((coverage.resolved, coverage.ambiguous), (1, 0));
}

#[test]
fn a_path_an_import_or_a_function_of_the_file_proves_a_std_name() {
    // `Store::len(..)` and `Self::add(..)` say whose method it is, a `use`
    // says which function, and `replace(..)` finds the one beside it.
    let (found, _) = calls(&["Store", "len"], Vec::new());
    assert_eq!(found, vec![(format!("{STORE}:Store::len"), false)]);
    let (found, _) = calls(&["Self", "add"], Vec::new());
    assert_eq!(found, vec![(format!("{LIB}:Local::add"), false)]);
    let named = import("", "join", &["crate", "store", "join"]);
    let (found, _) = calls(&["join"], vec![named]);
    assert_eq!(found, vec![(format!("{STORE}:join"), false)]);
    let (found, _) = calls(&["replace"], Vec::new());
    assert_eq!(found, vec![(format!("{LIB}:replace"), false)]);
}

#[test]
fn a_guess_never_makes_a_certain_chain() {
    let graph = graph(vec![method_call(0, "len")], Vec::new());
    let (caller, len) = (
        node(&graph, LIB, "caller"),
        node(&graph, STORE, "Store::len"),
    );
    assert_eq!(graph.called_from(&[caller]).get(&len), Some(&false));
    assert_eq!(graph.blast_radius(&[len], 1).uncertain.len(), 1);
}
