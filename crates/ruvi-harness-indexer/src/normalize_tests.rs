//! Tests for layout normalization: rustfmt's layout choices keep the hash,
//! and nothing with a different meaning collapses into the same hash.

use collective::cartography::wire::BlobResult;
use collective::memory::anchor::TaggedHash;

use crate::index::index_blob;

/// Hash of the first symbol of `source`.
fn hash(source: &str) -> TaggedHash {
    match index_blob(source.as_bytes()) {
        BlobResult::Ok { symbols, .. } => symbols[0].hash.clone(),
        BlobResult::Skipped { reason, .. } => panic!("skipped {reason:?}: {source}"),
    }
}

#[test]
fn rustfmt_layout_choices_keep_the_hash() {
    // Verifies each layout change rustfmt makes between one-line and
    // vertical forms: trailing commas in lists, leading `|`, arm commas,
    // single-expression blocks around closure bodies and arms, `;` after a
    // wrapped `return`, and trailing commas inside macro and attribute
    // arguments.
    let pairs = [
        ("fn f(a: u8, b: u8) {}", "fn f(\n a: u8,\n b: u8,\n) {}"),
        ("struct S { a: u8 }", "struct S {\n a: u8,\n}"),
        ("struct S(u8);", "struct S(u8,);"),
        ("enum E { A, B }", "enum E { A, B, }"),
        (
            "fn f<T: Copy, U>() where T: Eq, U: Eq {}",
            "fn f<T: Copy, U,>() where T: Eq, U: Eq, {}",
        ),
        (
            "fn f() { g(1, 2); x.m(1, 2); }",
            "fn f() { g(1, 2,); x.m(1, 2,); }",
        ),
        (
            "fn f() { let [a, b] = [1, 2]; }",
            "fn f() { let [a, b,] = [1, 2,]; }",
        ),
        (
            "fn f() { let S { a, b } = s; }",
            "fn f() { let S { a, b, } = s; }",
        ),
        (
            "fn f() { S { a: 1, b: 2 }; }",
            "fn f() { S { a: 1, b: 2, }; }",
        ),
        ("type T = (u8, u16);", "type T = (u8, u16,);"),
        ("type F = fn(u8, u16);", "type F = fn(u8, u16,);"),
        ("type V = Vec<u8>;", "type V = Vec<u8,>;"),
        ("mod m { use a::{b, c}; }", "mod m { use a::{b, c,}; }"),
        (
            "fn f() { match x { A | B => 1, _ => 2 } }",
            "fn f() { match x { | A | B => 1, _ => 2, } }",
        ),
        (
            "fn f() { match x { A => {} B => 2 } }",
            "fn f() { match x { A => {}, B => { 2 } } }",
        ),
        (
            "fn f() { match x { A => return 1, _ => 2 } }",
            "fn f() { match x { A => { return 1; } _ => 2 } }",
        ),
        (
            "fn f() { let g = |a| a + 1; }",
            "fn f() { let g = |a,| { a + 1 }; }",
        ),
        (
            "fn f() { assert_eq!(a, b); }",
            "fn f() { assert_eq!(\n a,\n b,\n); }",
        ),
        (
            "fn f() { assert!(v.iter().all(|b| b > 1)); }",
            "fn f() { assert!(v.iter().all(|b| { b > 1 })); }",
        ),
        (
            "#[derive(Debug, Clone)] struct S;",
            "#[derive(\n Debug,\n Clone,\n)] struct S;",
        ),
        ("fn f() { m! { a, b } }", "fn f() { m! { a, b, } }"),
    ];
    for (one_line, vertical) in pairs {
        assert_eq!(hash(one_line), hash(vertical), "{one_line}  vs  {vertical}");
    }
}

#[test]
fn meaningful_differences_keep_distinct_hashes() {
    // Verifies the normalization never merges programs that mean different
    // things: a one-element tuple vs. parentheses (in code and in macro
    // arguments), a struct literal's `..base` vs. a range, a closure with a
    // return type, a block that discards its value, and `macro_rules!`
    // matcher commas.
    let pairs = [
        ("fn f() { let t = (x,); }", "fn f() { let t = (x); }"),
        ("type T = (u8,);", "type T = (u8);"),
        ("fn f() { m!((x,)); }", "fn f() { m!((x)); }"),
        (
            "fn f() { m!{ match (x,) {} } }",
            "fn f() { m!{ match (x) {} } }",
        ),
        ("fn f() { S { a: 1, ..b }; }", "fn f() { S { a: 1..b }; }"),
        (
            "fn f() { let g = || -> u8 { 1 }; }",
            "fn f() { let g = || 1; }",
        ),
        (
            "fn f() { match x { _ => { g(); } } }",
            "fn f() { match x { _ => g() } }",
        ),
        (
            "macro_rules! m { ($a:expr,) => {} }",
            "macro_rules! m { ($a:expr) => {} }",
        ),
    ];
    for (a, b) in pairs {
        assert_ne!(hash(a), hash(b), "{a}  vs  {b}");
    }
}
