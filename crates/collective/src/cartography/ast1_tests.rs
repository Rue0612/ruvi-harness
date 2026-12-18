//! Tests for the `ast1` hash encoding.
//!
//! The golden digests were computed independently (Python `hashlib` over the
//! byte layout written out in the design, §4), so they pin the encoding
//! itself, not just this implementation's agreement with itself.

use super::ast1::*;

const EMPTY_STREAM: &str =
    "sha256-ast1:e23fe00e919873addf7ed19fd0043035276a667fd2e0bc2d04bd863f76586126";
const FN_A: &str = "sha256-ast1:ff1b14c6ee0ab21742c95a88f8753dbbd7d5aad3e4a67c8508a22eca76d153a1";
const MIXED: &str = "sha256-ast1:c309a14a05aba803e261afe06bc89a9692167f82d50b3cdf882f90fba28bd0f2";

/// `fn a() {}` as the helper would feed it.
fn feed_fn_a(h: &mut Ast1Hasher) {
    h.ident("fn").unwrap();
    h.ident("a").unwrap();
    h.open_group(Delimiter::Parenthesis);
    h.close_group().unwrap();
    h.open_group(Delimiter::Brace);
    h.close_group().unwrap();
}

#[test]
fn domain_tag_is_built_from_the_named_parts() {
    // Verifies the hashed prefix names this scheme and the exact parser pin,
    // so changing either constant cannot leave a stale tag behind.
    let expected = format!("ruvi-symbol-hash\0{AST1_SCHEME}\0{AST1_PARSER_PIN}\0");
    assert_eq!(AST1_DOMAIN_TAG, expected.as_bytes());
}

#[test]
fn golden_digests_match_the_documented_encoding() {
    // Verifies the byte layout (tags, u32le lengths and chars, spacing and
    // delimiter bytes, domain tag) against digests computed outside Rust.
    // A failure here means stored anchors would silently stop matching.
    assert_eq!(Ast1Hasher::new().finish().unwrap().as_str(), EMPTY_STREAM);

    let mut h = Ast1Hasher::new();
    feed_fn_a(&mut h);
    assert_eq!(h.finish().unwrap().as_str(), FN_A);

    let mut h = Ast1Hasher::new();
    h.ident("x").unwrap();
    h.punct(':', Spacing::Joint);
    h.punct(':', Spacing::Alone);
    h.ident("y").unwrap();
    h.open_group(Delimiter::Bracket);
    h.literal("1u8").unwrap();
    h.close_group().unwrap();
    h.open_group(Delimiter::None);
    h.ident("é").unwrap();
    h.close_group().unwrap();
    assert_eq!(h.finish().unwrap().as_str(), MIXED);
}

#[test]
fn output_is_a_valid_symbol_tagged_hash() {
    // Verifies the text form round-trips through the memory anchor parser,
    // so a computed hash can be stored in a `symbol` anchor as is.
    let hash = Ast1Hasher::new().finish().unwrap();
    let parsed = crate::memory::anchor::TaggedHash::parse(hash.as_str()).unwrap();
    assert_eq!(parsed, hash);
}

#[test]
fn token_boundaries_and_kinds_change_the_hash() {
    // Verifies the length prefixes and kind tags keep distinct streams apart:
    // `ab` vs `a b`, and an identifier vs a literal with the same text.
    let one = |f: &dyn Fn(&mut Ast1Hasher)| {
        let mut h = Ast1Hasher::new();
        f(&mut h);
        h.finish().unwrap()
    };
    let joined = one(&|h| h.ident("ab").unwrap());
    let split = one(&|h| {
        h.ident("a").unwrap();
        h.ident("b").unwrap();
    });
    let literal = one(&|h| h.literal("ab").unwrap());
    assert_ne!(joined, split);
    assert_ne!(joined, literal);
}

#[test]
fn spacing_and_delimiter_change_the_hash() {
    // Verifies `::` (joint) differs from `: :` (alone) and `()` from `[]`,
    // since both change what the code means.
    let punct = |s| {
        let mut h = Ast1Hasher::new();
        h.punct(':', s);
        h.finish().unwrap()
    };
    assert_ne!(punct(Spacing::Joint), punct(Spacing::Alone));
    let group = |d| {
        let mut h = Ast1Hasher::new();
        h.open_group(d);
        h.close_group().unwrap();
        h.finish().unwrap()
    };
    assert_ne!(group(Delimiter::Parenthesis), group(Delimiter::Bracket));
}

#[test]
fn unbalanced_groups_are_refused() {
    // Verifies a malformed walk never yields a hash, so a helper bug cannot
    // produce an anchor for a stream that does not describe a real item.
    let mut h = Ast1Hasher::new();
    assert_eq!(h.close_group(), Err(Ast1Error::UnmatchedClose));

    let mut h = Ast1Hasher::new();
    h.open_group(Delimiter::Brace);
    h.open_group(Delimiter::Parenthesis);
    h.close_group().unwrap();
    assert_eq!(h.finish(), Err(Ast1Error::UnclosedGroups(1)));
}

#[test]
fn member_encodings_splice_into_the_parent() {
    // Verifies the identity the helper relies on to hash a braced parent
    // without rendering its members twice: the parent's encoding is its
    // header (members left out) minus the closing byte, then each member's
    // encoding, then the closing byte. Hashing it matches feeding the whole
    // stream to the hasher.
    let member = |name: &str| {
        let mut e = Ast1Encoder::new();
        e.ident("fn").unwrap();
        e.ident(name).unwrap();
        e.open_group(Delimiter::Parenthesis);
        e.close_group().unwrap();
        e.open_group(Delimiter::Brace);
        e.close_group().unwrap();
        e.finish().unwrap()
    };
    let mut header = Ast1Encoder::new();
    header.ident("impl").unwrap();
    header.ident("S").unwrap();
    header.open_group(Delimiter::Brace);
    header.close_group().unwrap();
    let header = header.finish().unwrap();

    let (open, close) = header.split_at(header.len() - 1);
    let spliced = [open, &member("a"), &member("b"), close].concat();

    let mut h = Ast1Hasher::new();
    h.ident("impl").unwrap();
    h.ident("S").unwrap();
    h.open_group(Delimiter::Brace);
    feed_fn_a(&mut h);
    h.ident("fn").unwrap();
    h.ident("b").unwrap();
    h.open_group(Delimiter::Parenthesis);
    h.close_group().unwrap();
    h.open_group(Delimiter::Brace);
    h.close_group().unwrap();
    h.close_group().unwrap();
    assert_eq!(hash_encoded(&spliced), h.finish().unwrap());
    assert_eq!(close, [GROUP_CLOSE_TAG]);
}
