//! The batch header parser: the only text the daemon reads back from the
//! persistent process before trusting a size.

use super::batch::parse_header;
use super::object_id::ObjectId;

const ID: &str = "a92e4edb1fc8e86066b57ff9c92004faf7f3bfb6";

/// A found object gives its id, type and size; missing and ambiguous names
/// give `None`.
#[test]
fn parses_found_and_missing() {
    let header = parse_header(format!("{ID} blob 12").as_bytes())
        .expect("header")
        .expect("found");
    assert_eq!(header.id, ObjectId::parse(ID).expect("id"));
    assert_eq!((header.kind.as_str(), header.size), ("blob", 12));
    assert_eq!(
        parse_header(format!("{ID} missing").as_bytes()).expect("missing"),
        None
    );
    assert_eq!(
        parse_header(format!("{ID}^{{tree}} ambiguous").as_bytes()).expect("ambiguous"),
        None
    );
}

/// Anything else is an error, so a size is never trusted from a garbled line.
#[test]
fn rejects_garbled_headers() {
    for line in [
        String::new(),
        format!("{ID} blob"),
        format!("{ID} blob -1"),
        format!("{ID} blob 12 extra"),
        "short blob 12".to_owned(),
        format!("{ID} blob 99999999999999999999999"),
    ] {
        assert!(parse_header(line.as_bytes()).is_err(), "{line:?}");
    }
    assert!(parse_header(b"\xff blob 1").is_err());
}
