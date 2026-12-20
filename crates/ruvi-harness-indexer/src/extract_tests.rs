//! Tests for symbol extraction, `ast1` normalization and per-blob skips.

use collective::cartography::symbol::{
    LineSpan, MAX_QUALNAME_BYTES, MAX_SYMBOLS_PER_FILE, SymbolKind, SymbolRecord,
};
use collective::cartography::wire::{BlobResult, MAX_BLOB_BYTES, SkipReason};

use std::fmt::Write as _;

use crate::index::index_blob;
use crate::precheck::MAX_BRACKET_DEPTH;
use crate::split::PARALLEL_MIN_BYTES;

fn symbols(source: &str) -> Vec<SymbolRecord> {
    match index_blob(source.as_bytes()) {
        BlobResult::Ok { symbols, .. } => symbols,
        BlobResult::Skipped { reason, .. } => panic!("skipped: {reason:?}"),
    }
}

fn skipped(bytes: &[u8]) -> SkipReason {
    match index_blob(bytes) {
        BlobResult::Skipped { reason, .. } => reason,
        BlobResult::Ok { .. } => panic!("expected a skip"),
    }
}

fn identities(source: &str) -> Vec<(SymbolKind, String)> {
    symbols(source)
        .into_iter()
        .map(|s| (s.kind, s.qualname))
        .collect()
}

#[test]
fn every_kind_gets_a_file_local_qualname() {
    // Verifies the identity rules of design §4: module-level items, inline
    // `mod` nesting, inherent and trait impls (`<T as Trait>`), and trait
    // and impl members, each with its harness kind.
    let source = r"
        fn free() {}
        struct S; enum E {} union U { a: u8 } const C: u8 = 0; static T: u8 = 0;
        type A = u8;
        macro_rules! m { () => {} }
        trait Store { fn save(&self); const K: u8; type Out; }
        impl S { fn new() -> Self { S } }
        impl Store for S { fn save(&self) {} const K: u8 = 1; type Out = (); }
        impl<'a> ::core::fmt::Debug for &'a dyn Store {}
        mod tests { fn roundtrip() {} mod deep { struct D; } }
        use std::io;
        println!();
    ";
    let expected = [
        (SymbolKind::Fn, "free"),
        (SymbolKind::Struct, "S"),
        (SymbolKind::Enum, "E"),
        (SymbolKind::Union, "U"),
        (SymbolKind::Const, "C"),
        (SymbolKind::Static, "T"),
        (SymbolKind::Type, "A"),
        (SymbolKind::Macro, "m"),
        (SymbolKind::Trait, "Store"),
        (SymbolKind::Method, "Store::save"),
        (SymbolKind::Const, "Store::K"),
        (SymbolKind::Type, "Store::Out"),
        (SymbolKind::Impl, "S"),
        (SymbolKind::Method, "S::new"),
        (SymbolKind::Impl, "<S as Store>"),
        (SymbolKind::Method, "<S as Store>::save"),
        (SymbolKind::Const, "<S as Store>::K"),
        (SymbolKind::Type, "<S as Store>::Out"),
        (SymbolKind::Impl, "<&'a dyn Store as core::fmt::Debug>"),
        (SymbolKind::Mod, "tests"),
        (SymbolKind::Fn, "tests::roundtrip"),
        (SymbolKind::Mod, "tests::deep"),
        (SymbolKind::Struct, "tests::deep::D"),
    ];
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(kind, name)| (kind, name.to_owned()))
        .collect();
    assert_eq!(identities(source), expected);
}

#[test]
fn line_spans_point_at_the_item_without_its_docs() {
    // Verifies 1-based inclusive lines per file, measured after doc
    // stripping, and that a second blob in the same run starts at line 1
    // again (span state is reset between blobs).
    let source = "/// Doc.\nfn a() {\n}\n\nstruct B;\n";
    let lines: Vec<_> = symbols(source).into_iter().map(|s| s.lines).collect();
    assert_eq!(
        lines,
        [LineSpan { start: 2, end: 3 }, LineSpan { start: 5, end: 5 }]
    );
    assert_eq!(symbols("fn c() {}")[0].lines, LineSpan { start: 1, end: 1 });
}

#[test]
fn docs_comments_and_formatting_keep_the_hash() {
    // Verifies the invariance promised by `ast1`: rustfmt-style
    // reformatting, comments, `///`, `//!`-style inner docs and explicit
    // `#[doc]` attributes at any depth do not change a symbol's hash.
    let plain = "fn f(x: u8) -> u8 { x + 1 }";
    let noisy = r#"
        /// Adds one.
        #[doc = "More docs."]
        fn   f(
            x: u8, // the input
        ) -> u8 {
            //! Inner doc.
            /* block */ x
                + 1
        }
    "#;
    assert_eq!(symbols(plain)[0].hash, symbols(noisy)[0].hash);
}

#[test]
fn any_token_change_changes_the_hash_but_not_the_identity() {
    // Verifies a body, signature, literal or attribute edit yields a new
    // hash under the same identity, so anchors notice the change.
    let base = symbols("fn f(x: u8) -> u8 { x + 1 }")[0].clone();
    for edited in [
        "fn f(x: u8) -> u8 { x + 2 }",
        "fn f(x: u16) -> u8 { x + 1 }",
        "#[inline] fn f(x: u8) -> u8 { x + 1 }",
        "fn f(x: u8) -> u8 { x+1+0 }",
    ] {
        let symbol = symbols(edited)[0].clone();
        assert_eq!((symbol.kind, &symbol.qualname), (base.kind, &base.qualname));
        assert_ne!(symbol.hash, base.hash, "same hash for {edited}");
    }
}

#[test]
fn impl_hash_covers_its_members() {
    // Verifies an `impl` symbol hashes its whole block, so a method edit
    // changes both the method and its impl.
    let before = symbols("impl S { fn a() {} fn b() {} }");
    let after = symbols("impl S { fn a() {} fn b() { 1; } }");
    assert_ne!(before[0].hash, after[0].hash);
    assert_eq!(before[1].hash, after[1].hash);
    assert_ne!(before[2].hash, after[2].hash);
}

#[test]
fn unusable_blobs_are_skipped_whole() {
    // Verifies each fail-closed path of design §1: invalid UTF-8, a parse
    // error (no partial symbols), nesting past the cap, and an oversized
    // blob all yield a skip, never a partial list.
    assert_eq!(skipped(&[0xff, 0xfe]), SkipReason::NotUtf8);
    assert_eq!(skipped(b"fn ok() {} fn broken( {}"), SkipReason::ParseError);
    let deep = format!(
        "const X: u8 = {}1{};",
        "(".repeat(MAX_BRACKET_DEPTH + 1),
        ")".repeat(MAX_BRACKET_DEPTH + 1)
    );
    assert_eq!(skipped(deep.as_bytes()), SkipReason::TooDeep);
    let huge = vec![b' '; usize::try_from(MAX_BLOB_BYTES).unwrap() + 1];
    assert_eq!(skipped(&huge), SkipReason::TooLarge);
}

#[test]
fn files_breaking_the_record_caps_are_skipped() {
    // Verifies the helper applies `collective`'s own validation, so it never
    // sends a list the daemon would refuse: too many symbols, or an impl
    // type rendered past the qualname cap.
    let many = "struct S;".repeat(MAX_SYMBOLS_PER_FILE + 1);
    assert_eq!(skipped(many.as_bytes()), SkipReason::InvalidSymbols);
    let long_type = format!("impl T{} {{}}", "x".repeat(MAX_QUALNAME_BYTES));
    assert_eq!(skipped(long_type.as_bytes()), SkipReason::InvalidSymbols);
}

#[test]
fn cfg_variants_share_an_identity() {
    // Verifies two `cfg` variants of one function are both reported, so the
    // daemon's `FileSymbols` can mark the identity unanchorable.
    let source = "#[cfg(unix)] fn serve() {}\n#[cfg(not(unix))] fn serve() {}";
    let found = symbols(source);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].qualname, found[1].qualname);
    assert_ne!(found[0].hash, found[1].hash);
}

/// A parse error says where the parser stopped, counted from 1, in the
/// whole file even when a large file is first cut into parts: a part that
/// fails sends the file back to one whole parse, whose position is the
/// file's own.
#[test]
fn parse_errors_carry_the_file_position() {
    let at = |source: &str| match index_blob(source.as_bytes()) {
        BlobResult::Skipped {
            reason: SkipReason::ParseError,
            at,
        } => at,
        other => panic!("expected a parse error: {other:?}"),
    };
    let small = at("fn ok() {}\nfn broken( {}\n").expect("position");
    assert_eq!((small.line, small.column), (2, 10));
    let good_lines = PARALLEL_MIN_BYTES / "fn f0() {}\n".len() + 1;
    let mut large = (0..good_lines).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "fn f{n}() {{}}");
        text
    });
    large.push_str("fn broken( {}\n");
    let deep = at(&large).expect("position");
    assert_eq!(deep.line, u32::try_from(good_lines + 1).unwrap());
}
