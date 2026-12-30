//! Tests for tagged hashes and anchors.

use super::anchor::*;
use serde_json::json;

fn sha1(c: char) -> String {
    format!("sha1:{}", c.to_string().repeat(SHA1_HEX_LEN))
}

fn h(c: char) -> TaggedHash {
    TaggedHash::parse(&sha1(c)).unwrap()
}

#[test]
fn parses_valid_sha1_and_sha256() {
    // Verifies both supported algorithms are accepted at their exact lengths.
    assert!(TaggedHash::parse(&sha1('a')).is_ok());
    let s256 = format!("sha256:{}", "0".repeat(SHA256_HEX_LEN));
    assert_eq!(TaggedHash::parse(&s256).unwrap().as_str(), s256);
}

#[test]
fn rejects_malformed_hashes() {
    // Verifies each rejection case yields the specific error, so a bad hash can
    // never enter the store.
    let long = "a".repeat(SHA1_HEX_LEN);
    assert_eq!(TaggedHash::parse(""), Err(AnchorError::MalformedHash));
    assert_eq!(TaggedHash::parse(&long), Err(AnchorError::MalformedHash));
    assert_eq!(
        TaggedHash::parse(&format!("md5:{long}")),
        Err(AnchorError::UnknownAlgorithm("md5".into()))
    );
    assert!(matches!(
        TaggedHash::parse("sha1:abc"),
        Err(AnchorError::WrongLength {
            expected: 40,
            actual: 3
        })
    ));
    assert!(matches!(
        TaggedHash::parse(&format!("sha256:{long}")),
        Err(AnchorError::WrongLength { expected: 64, .. })
    ));
    assert_eq!(
        TaggedHash::parse(&format!("sha1:{}", "A".repeat(SHA1_HEX_LEN))),
        Err(AnchorError::NotLowercaseHex)
    );
    assert_eq!(
        TaggedHash::parse(&format!("sha1:{}", "g".repeat(SHA1_HEX_LEN))),
        Err(AnchorError::NotLowercaseHex)
    );
}

#[test]
fn anchors_round_trip_to_exact_json_shape() {
    // Verifies the on-disk JSON shape of every variant and that it round-trips.
    let cases = [
        (
            Anchor::File {
                path: "src/a.rs".into(),
                blob: h('a'),
            },
            json!({"kind": "file", "path": "src/a.rs", "blob": sha1('a')}),
        ),
        (
            Anchor::Symbol {
                path: "src/a.rs".into(),
                qualname: "crate::a::run".into(),
                symbol_kind: "fn".into(),
                hash: h('b'),
            },
            json!({"kind": "symbol", "path": "src/a.rs", "qualname": "crate::a::run",
                   "symbol_kind": "fn", "hash": sha1('b')}),
        ),
        (Anchor::Repo {}, json!({"kind": "repo"})),
    ];
    for (anchor, expected) in cases {
        assert_eq!(serde_json::to_value(&anchor).unwrap(), expected);
        assert_eq!(serde_json::from_value::<Anchor>(expected).unwrap(), anchor);
    }
}

#[test]
fn deserialization_rejects_bad_hash_and_unknown_fields() {
    // Verifies deserialization goes through `parse` and refuses unknown fields.
    let bad_hash = json!({"kind": "file", "path": "a.rs", "blob": "sha1:xyz"});
    assert!(serde_json::from_value::<Anchor>(bad_hash).is_err());
    let extra = json!({"kind": "file", "path": "a.rs", "blob": sha1('a'), "extra": 1});
    assert!(serde_json::from_value::<Anchor>(extra).is_err());
}

#[test]
fn validate_checks_paths_and_qualname() {
    // Verifies path and qualname invariants, including the accepted case.
    let file = |p: &str| Anchor::File {
        path: p.into(),
        blob: h('a'),
    };
    assert!(file("src/a.rs").validate().is_ok());
    for bad in ["", "/etc/passwd", "../x", "a/../b", "a\\b", "a\0b"] {
        assert!(
            matches!(file(bad).validate(), Err(AnchorError::InvalidPath(_))),
            "{bad:?} should be rejected"
        );
    }
    let symbol = |q: &str| Anchor::Symbol {
        path: "a.rs".into(),
        qualname: q.into(),
        symbol_kind: "fn".into(),
        hash: h('a'),
    };
    assert!(symbol("a::b").validate().is_ok());
    assert_eq!(symbol("").validate(), Err(AnchorError::EmptyQualname));
    // An empty symbol kind would make two different symbols with the same
    // qualname indistinguishable, so it is rejected like an empty qualname.
    let no_kind = Anchor::Symbol {
        path: "src/a.rs".into(),
        qualname: "a::b".into(),
        symbol_kind: String::new(),
        hash: h('a'),
    };
    assert_eq!(no_kind.validate(), Err(AnchorError::EmptySymbolKind));
    assert!(Anchor::Repo {}.validate().is_ok());
}

#[test]
fn is_valid_in_compares_hash_against_queried_tree() {
    // Verifies validity: match is valid, mismatch or unresolved is invalid,
    // and Repo anchors are always valid.
    let file = Anchor::File {
        path: "a.rs".into(),
        blob: h('a'),
    };
    let symbol = Anchor::Symbol {
        path: "a.rs".into(),
        qualname: "a::b".into(),
        symbol_kind: "fn".into(),
        hash: h('a'),
    };
    for anchor in [&file, &symbol] {
        assert!(anchor.is_valid_in(Some(&h('a'))));
        assert!(!anchor.is_valid_in(Some(&h('b'))));
        assert!(!anchor.is_valid_in(None));
    }
    assert!(Anchor::Repo {}.is_valid_in(None));
    assert!(Anchor::Repo {}.is_valid_in(Some(&h('a'))));
}
