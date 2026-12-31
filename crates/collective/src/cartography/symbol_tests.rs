//! Tests for per-file symbol validation and symbol anchors.

use super::ast1::Ast1Hasher;
use super::symbol::*;
use crate::memory::anchor::{Anchor, TaggedHash};

fn ast1(name: &str) -> TaggedHash {
    let mut h = Ast1Hasher::new();
    h.ident(name).unwrap();
    h.finish().unwrap()
}

fn record(qualname: &str, kind: SymbolKind, body: &str) -> SymbolRecord {
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind,
        hash: ast1(body),
        lines: LineSpan { start: 1, end: 3 },
    }
}

fn file(symbols: Vec<SymbolRecord>) -> FileSymbols {
    FileSymbols::new("src/store.rs".to_owned(), symbols).unwrap()
}

#[test]
fn kind_names_round_trip_and_match_serde() {
    // Verifies the anchor name, `from_name` and the serialized form agree for
    // every kind, so an anchor written today resolves to the same kind later.
    for kind in SymbolKind::ALL {
        assert_eq!(SymbolKind::from_name(kind.as_str()), Some(kind));
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, format!("\"{}\"", kind.as_str()));
    }
    assert_eq!(SymbolKind::from_name("function"), None);
}

#[test]
fn unique_symbol_gives_a_valid_anchor() {
    // Verifies the anchor carries path, identity and current hash, and that
    // it is valid in this file's tree and stops being valid after an edit.
    let symbols = file(vec![record("Store::save", SymbolKind::Method, "v1")]);
    let anchor = symbols.anchor("Store::save", SymbolKind::Method).unwrap();
    anchor.validate().unwrap();
    assert!(anchor.is_valid_in(symbols.current_hash(&anchor)));

    let edited = file(vec![record("Store::save", SymbolKind::Method, "v2")]);
    assert!(!anchor.is_valid_in(edited.current_hash(&anchor)));
}

#[test]
fn identity_includes_the_kind() {
    // Verifies a struct and a fn with the same name are different symbols,
    // not an ambiguity (common for tuple-struct constructors and modules).
    let symbols = file(vec![
        record("Store", SymbolKind::Struct, "a"),
        record("Store", SymbolKind::Mod, "b"),
    ]);
    assert!(symbols.lookup("Store", SymbolKind::Struct).is_ok());
    assert!(symbols.lookup("Store", SymbolKind::Mod).is_ok());
    assert_eq!(
        symbols.lookup("Store", SymbolKind::Fn),
        Err(Unanchorable::NotFound)
    );
}

#[test]
fn duplicate_identity_is_unanchorable() {
    // Verifies the fail-closed rule: `cfg` variants sharing qualname and kind
    // are refused as anchors and never resolve, instead of one being picked.
    let symbols = file(vec![
        record("imp::open", SymbolKind::Fn, "unix"),
        record("imp::open", SymbolKind::Fn, "windows"),
        record("imp::open", SymbolKind::Fn, "wasm"),
    ]);
    assert_eq!(
        symbols.anchor("imp::open", SymbolKind::Fn),
        Err(Unanchorable::Ambiguous(3))
    );
    let earlier = file(vec![record("imp::open", SymbolKind::Fn, "unix")])
        .anchor("imp::open", SymbolKind::Fn)
        .unwrap();
    assert_eq!(symbols.current_hash(&earlier), None);
}

#[test]
fn current_hash_ignores_other_paths_kinds_and_anchor_types() {
    // Verifies an anchor only resolves against its own file and a known kind.
    let symbols = file(vec![record("run", SymbolKind::Fn, "a")]);
    let hash = ast1("a");
    let anchor = |path: &str, kind: &str| Anchor::Symbol {
        path: path.to_owned(),
        qualname: "run".to_owned(),
        symbol_kind: kind.to_owned(),
        hash: hash.clone(),
    };
    assert!(
        symbols
            .current_hash(&anchor("src/store.rs", "fn"))
            .is_some()
    );
    assert_eq!(symbols.current_hash(&anchor("src/other.rs", "fn")), None);
    assert_eq!(
        symbols.current_hash(&anchor("src/store.rs", "function")),
        None
    );
    assert_eq!(symbols.current_hash(&Anchor::Repo {}), None);
}

#[test]
fn hostile_records_refuse_the_whole_file() {
    // Verifies each validation on untrusted helper output, and that one bad
    // record rejects the list instead of keeping a partial one.
    let ok = record("a", SymbolKind::Fn, "x");
    let check = |bad: SymbolRecord| {
        FileSymbols::new("src/a.rs".to_owned(), vec![ok.clone(), bad]).unwrap_err()
    };
    for (qualname, reason) in [
        ("", "empty"),
        ("a::", "empty segment"),
        ("::a", "empty segment"),
        ("a\nb", "control character"),
    ] {
        assert_eq!(
            check(record(qualname, SymbolKind::Fn, "x")),
            SymbolError::InvalidQualname { index: 1, reason }
        );
    }
    let long = "a".repeat(MAX_QUALNAME_BYTES + 1);
    assert!(matches!(
        check(record(&long, SymbolKind::Fn, "x")),
        SymbolError::InvalidQualname {
            reason: "too long",
            ..
        }
    ));
    let mut plain_sha = ok.clone();
    plain_sha.hash = TaggedHash::parse(&format!("sha256:{}", "0".repeat(64))).unwrap();
    assert_eq!(check(plain_sha), SymbolError::WrongHashScheme(1));
    for (start, end) in [(0, 1), (5, 4)] {
        let mut bad = ok.clone();
        bad.lines = LineSpan { start, end };
        assert_eq!(check(bad), SymbolError::InvalidLines(1));
    }
}

#[test]
fn bad_paths_and_oversized_lists_are_refused() {
    // Verifies the path rules shared with memory anchors and the per-file cap.
    assert!(matches!(
        FileSymbols::new("../etc/passwd".to_owned(), vec![]),
        Err(SymbolError::Path(_))
    ));
    let many = vec![record("a", SymbolKind::Fn, "x"); MAX_SYMBOLS_PER_FILE + 1];
    assert_eq!(
        FileSymbols::new("src/a.rs".to_owned(), many).unwrap_err(),
        SymbolError::TooManySymbols(MAX_SYMBOLS_PER_FILE + 1)
    );
}

#[test]
fn impl_qualnames_are_accepted() {
    // Verifies the qualname forms the design lists (trait impls with spaces
    // and angle brackets, nested paths) pass validation.
    let symbols = file(vec![
        record("<CollectiveStore as Store>::save", SymbolKind::Method, "a"),
        record("tests::roundtrip", SymbolKind::Fn, "b"),
    ]);
    assert_eq!(symbols.symbols().len(), 2);
    assert_eq!(symbols.path(), "src/store.rs");
}
