//! Tests for names that reach a symbol through a module's `use`, and for
//! the type that a path goes through.

use super::graph::{EdgeKind, SymbolGraph};
use super::graph_tests::{build, import, node, reference, symbols, targets};
use super::refs::{FileRefs, Import, RefKind, SymbolRef};
use super::symbol::SymbolKind;

const APP: &str = "crates/app/src/main.rs";
const UI: &str = "crates/screen/src/ui/mod.rs";
const DIALOG: &str = "crates/screen/src/ui/dialog.rs";
const OTHER: &str = "crates/other/src/lib.rs";

/// `run` of crate `app` with `refs` and `imports`, beside crate `screen`,
/// whose module `ui` has `reexports` of its private module `dialog`.
fn graph(refs: Vec<SymbolRef>, imports: Vec<Import>, reexports: Vec<Import>) -> SymbolGraph {
    let run = symbols(APP, &[("run", SymbolKind::Fn, "run")]);
    let ui = symbols(UI, &[]);
    let dialog = symbols(
        DIALOG,
        &[
            ("render", SymbolKind::Fn, "render"),
            ("Dialog", SymbolKind::Enum, "enum"),
            ("Dialog", SymbolKind::Impl, "impl"),
            ("Dialog::open", SymbolKind::Method, "open"),
        ],
    );
    // The same names somewhere else must not be taken for these.
    let other = symbols(OTHER, &[("render", SymbolKind::Fn, "other")]);
    let ui_refs = FileRefs {
        refs: Vec::new(),
        imports: reexports,
        written: Vec::new(),
    };
    build(&[
        (
            run,
            FileRefs {
                refs,
                imports,
                written: Vec::new(),
            },
        ),
        (ui, ui_refs),
        (dialog, FileRefs::default()),
        (other, FileRefs::default()),
    ])
}

fn links(graph: &SymbolGraph, kind: EdgeKind) -> Vec<(String, bool)> {
    targets(graph, node(graph, APP, "run"), kind)
}

fn calls(imports: Vec<Import>, reexports: Vec<Import>) -> Vec<(String, bool)> {
    let call = reference(0, RefKind::Calls, &["render"]);
    links(&graph(vec![call], imports, reexports), EdgeKind::Calls)
}

#[test]
fn a_name_is_followed_through_the_use_of_its_module() {
    // `pub use dialog::render` in `ui`, as most modules hide their files.
    // `ui::render` was no symbol's full name, so its users were lost.
    let render = vec![(format!("{DIALOG}:render"), false)];
    let through_ui = || vec![import("", "render", &["screen", "ui", "render"])];
    let named = vec![import("", "render", &["dialog", "render"])];
    assert_eq!(calls(through_ui(), named), render);
    let glob = vec![import("", "", &["self", "dialog"])];
    assert_eq!(calls(through_ui(), glob), render);
    let renamed = vec![import("", "draw", &["dialog", "render"])];
    let by_new_name = vec![import("", "render", &["screen", "ui", "draw"])];
    assert_eq!(calls(by_new_name, renamed), render);
    // Without that `use`, nothing says that `ui::render` is `dialog`'s.
    assert_eq!(calls(through_ui(), Vec::new()), Vec::new());
}

#[test]
fn modules_that_use_each_other_end() {
    let loops = vec![
        import("", "", &["crate", "ui"]),
        import("", "render", &["crate", "ui", "render"]),
        import("", "render", &["crate", "ui", "ui", "render"]),
    ];
    let through_ui = vec![import("", "render", &["screen", "ui", "render"])];
    assert_eq!(calls(through_ui, loops), Vec::new());
}

#[test]
fn a_path_through_a_type_uses_the_type_once() {
    // A variant and a derived `default` aren't symbols, so a function that
    // only wrote `Dialog::Closed` didn't use `Dialog` at all.
    let imports = vec![import("", "Dialog", &["screen", "ui", "dialog", "Dialog"])];
    let refs = vec![
        reference(0, RefKind::Calls, &["Dialog", "default"]),
        reference(0, RefKind::Calls, &["Dialog", "open"]),
        reference(0, RefKind::ReferencesType, &["Dialog", "Closed"]),
    ];
    let graph = graph(refs, imports, Vec::new());
    let open = vec![(format!("{DIALOG}:Dialog::open"), false)];
    assert_eq!(links(&graph, EdgeKind::Calls), open);
    // The type and its `impl` block, once each.
    let dialog = (format!("{DIALOG}:Dialog"), false);
    assert_eq!(
        links(&graph, EdgeKind::ReferencesType),
        vec![dialog.clone(), dialog]
    );
    assert_eq!(graph.coverage().resolved, 3);
}

#[test]
fn a_path_through_a_function_name_is_no_use_of_it() {
    // `render::Error` is a module's, not the function's.
    let refs = vec![reference(0, RefKind::ReferencesType, &["render", "Error"])];
    let graph = graph(refs, Vec::new(), Vec::new());
    assert_eq!(links(&graph, EdgeKind::ReferencesType), Vec::new());
    assert_eq!(graph.coverage().unresolved, 1);
}
