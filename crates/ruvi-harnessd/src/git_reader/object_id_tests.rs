//! `ObjectId` accepts only full lowercase SHA-1 hex, because it is the only
//! value the reader passes to git: anything else could be revision syntax or
//! an option.

use super::{InvalidObjectId, ObjectId};

const VALID: &str = "a92e4edb1fc8e86066b57ff9c92004faf7f3bfb6";

/// A full lowercase id round-trips unchanged.
#[test]
fn parses_full_lowercase_hex() {
    let id = ObjectId::parse(VALID).expect("valid id");
    assert_eq!(id.as_str(), VALID);
    assert_eq!(id.to_string(), VALID);
}

/// Revision syntax, options, short or SHA-256 ids, uppercase and non-hex text
/// never become an id.
#[test]
fn rejects_everything_else() {
    let sha256 = "a".repeat(64);
    let rejected = [
        "",
        "HEAD",
        "--output=/tmp/x",
        &VALID[..39],
        &VALID.to_uppercase(),
        "a92e4edb1fc8e86066b57ff9c92004faf7f3bfbg",
        "a92e4edb1fc8e86066b57ff9c92004faf7f3bfb6^{tree}",
        sha256.as_str(),
        " a92e4edb1fc8e86066b57ff9c92004faf7f3bfb",
    ];
    for text in rejected {
        assert_eq!(ObjectId::parse(text), Err(InvalidObjectId), "{text:?}");
    }
}
