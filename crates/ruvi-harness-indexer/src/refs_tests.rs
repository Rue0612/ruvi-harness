//! Tests for raw references and imports.

use collective::cartography::refs::{FileRefs, Import, RefKind};
use collective::cartography::wire::BlobResult;

use crate::index::index_blob;

fn file_refs(source: &str) -> (Vec<String>, FileRefs) {
    match index_blob(source.as_bytes()) {
        BlobResult::Ok { symbols, refs } => {
            (symbols.into_iter().map(|s| s.qualname).collect(), refs)
        }
        BlobResult::Skipped { reason, .. } => panic!("skipped: {reason:?}"),
    }
}

/// The references of `qualname`, as `(kind, "a::b")` pairs.
fn refs_from(source: &str, qualname: &str) -> Vec<(RefKind, String)> {
    let (names, refs) = file_refs(source);
    let index = names
        .iter()
        .position(|name| name == qualname)
        .expect("symbol");
    refs.refs
        .into_iter()
        .filter(|r| usize::try_from(r.from).unwrap() == index)
        .map(|r| (r.kind, r.path.join("::")))
        .collect()
}

#[test]
fn functions_report_calls_and_types() {
    // Verifies calls by path and by method name, types in the signature, in
    // the body, in patterns and in struct literals, macro arguments that
    // parse as expressions, and that primitives and duplicates are left out.
    let source = r"
        fn run(store: &Store, n: u32) -> Result<Report, Error> {
            let point = Point { x: 1 };
            if let Some(Shape::Circle(r)) = make(n) { draw(r); }
            store.save(point);
            assert_eq!(helpers::check(n), true);
            draw(n);
            Ok(Report::new())
        }
    ";
    let refs = refs_from(source, "run");
    let expected = [
        (RefKind::Calls, "Ok"),
        (RefKind::Calls, "Report::new"),
        (RefKind::Calls, "draw"),
        (RefKind::Calls, "helpers::check"),
        (RefKind::Calls, "make"),
        (RefKind::Calls, "save"),
        (RefKind::ReferencesType, "Error"),
        (RefKind::ReferencesType, "Point"),
        (RefKind::ReferencesType, "Report"),
        (RefKind::ReferencesType, "Result"),
        (RefKind::ReferencesType, "Shape::Circle"),
        (RefKind::ReferencesType, "Some"),
        (RefKind::ReferencesType, "Store"),
    ];
    let expected: Vec<_> = expected
        .iter()
        .map(|(k, p)| (*k, (*p).to_owned()))
        .collect();
    assert_eq!(refs, expected);
}

#[test]
fn impl_blocks_own_only_their_header() {
    // Verifies an `impl Trait for Type` reports the trait as `implements`
    // and the self type as a type reference, while its methods report their
    // own bodies; a trait reports its supertraits.
    let source = r"
        trait Store: Backend {}
        impl Store for Disk {
            fn save(&self) { flush(); }
        }
    ";
    assert_eq!(
        refs_from(source, "Store"),
        [(RefKind::ReferencesType, "Backend".to_owned())]
    );
    assert_eq!(
        refs_from(source, "<Disk as Store>"),
        [
            (RefKind::ReferencesType, "Disk".to_owned()),
            (RefKind::Implements, "Store".to_owned()),
        ]
    );
    assert_eq!(
        refs_from(source, "<Disk as Store>::save"),
        [(RefKind::Calls, "flush".to_owned())]
    );
}

#[test]
fn modules_and_macro_definitions_name_nothing() {
    let source = r"
        mod inner { fn f() { g(); } }
        macro_rules! m { () => { h() }; }
    ";
    assert_eq!(refs_from(source, "inner"), Vec::new());
    assert_eq!(refs_from(source, "m"), Vec::new());
    assert_eq!(
        refs_from(source, "inner::f"),
        [(RefKind::Calls, "g".to_owned())]
    );
}

#[test]
fn a_path_that_is_not_called_is_reported() {
    // Verifies constants, variants and functions given as values, that a
    // callee isn't reported twice, and that a local variable is left out.
    let source = r"
        fn run(size: usize) -> bool {
            let shape = if size > MAX_SIZE { Shape::Empty } else { Shape::of(size) };
            size.min(limits::LOWEST);
            matches!(shape, Shape::Empty) || [size].iter().any(checks::is_odd)
        }
    ";
    let expected = [
        (RefKind::Calls, "Shape::of"),
        (RefKind::Calls, "any"),
        (RefKind::Calls, "iter"),
        (RefKind::Calls, "min"),
        (RefKind::ReferencesType, "MAX_SIZE"),
        (RefKind::ReferencesType, "Shape::Empty"),
        (RefKind::ReferencesType, "checks::is_odd"),
        (RefKind::ReferencesType, "limits::LOWEST"),
    ];
    let expected = expected.map(|(kind, path)| (kind, path.to_owned()));
    assert_eq!(refs_from(source, "run"), expected);
}

fn import(scope: &str, alias: &str, path: &str) -> Import {
    Import {
        scope: scope.to_owned(),
        alias: alias.to_owned(),
        path: path.split("::").map(str::to_owned).collect(),
    }
}

#[test]
fn use_items_become_imports() {
    // Verifies names, renames, `self` in a group, globs, nested groups and
    // the scope of an inline module; `use` inside a function is left out.
    let source = r"
        use std::collections::{self, HashMap as Map};
        use crate::store::*;
        use super::{a::{B, c::D}};
        mod tests {
            use super::Thing;
            fn f() { use inner::Hidden; }
        }
    ";
    let (_, refs) = file_refs(source);
    assert_eq!(
        refs.imports,
        [
            import("", "collections", "std::collections"),
            import("", "Map", "std::collections::HashMap"),
            import("", "", "crate::store"),
            import("", "B", "super::a::B"),
            import("", "D", "super::a::c::D"),
            import("tests", "Thing", "super::Thing"),
        ]
    );
}
