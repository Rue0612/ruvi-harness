//! What the check for secrets finds in a push, and that it never says what.

use super::*;
use crate::supervisor::REVIEW_ERROR;
use crate::test_agent::{Fixture, fixture};

/// A value of the project's `.env`, which has no known shape.
const PASSWORD: &str = "correct-horse-battery";
/// The shape of a known key, in two parts so that no scanner takes this file
/// for a leak.
const KEY: (&str, &str) = ("gh", "p_0123456789abcdefghijABCDEFGHIJ012345");

fn key() -> String {
    format!("{}{}", KEY.0, KEY.1)
}

fn with_env() -> Fixture {
    let fx = fixture();
    let env = format!("DB_PASSWORD={PASSWORD}\n");
    std::fs::write(fx.repo.join(".env"), env).unwrap();
    fx
}

fn check(fx: &Fixture, files: &Value, title: &str, text: &str) -> Value {
    let params = json!({ "files": files, "title": title, "text": text });
    let answer = fx.call("review/secrets", &params).unwrap();
    for secret in [PASSWORD, &key()] {
        assert!(!answer.to_string().contains(secret), "{answer}");
    }
    answer["found"].clone()
}

#[test]
fn a_secret_in_an_added_line_names_the_file() {
    let fx = with_env();
    let files = json!([
        { "path": "a.rs", "before": "a\nb\n", "after": format!("a\nlet p = \"{PASSWORD}\";\nb\n") },
        { "path": "b.rs", "before": null, "after": format!("key: {}\n", key()) },
        { "path": "c.rs", "before": "a\n", "after": "b\n" },
    ]);
    assert_eq!(check(&fx, &files, "Fix", "Text"), json!(["a.rs", "b.rs"]));
}

/// The push adds none of it.
#[test]
fn a_secret_that_was_there_or_that_goes_is_no_leak() {
    let fx = with_env();
    let old = format!("{}\na\n", key());
    let files = json!([
        { "path": "a.rs", "before": old, "after": format!("{old}b\n") },
        { "path": "b.rs", "before": old, "after": "a\n" },
        { "path": "c.rs", "before": old, "after": null },
    ]);
    assert_eq!(check(&fx, &files, "Fix", "Text"), json!([]));
}

/// A line that moved is an added one: the code on GitHub may lack it.
#[test]
fn a_secret_that_moved_counts() {
    let fx = with_env();
    let files = json!([{
        "path": "a.rs",
        "before": format!("{PASSWORD}\na\nb\n"),
        "after": format!("a\n{PASSWORD}\nb\n"),
    }]);
    assert_eq!(check(&fx, &files, "Fix", "Text"), json!(["a.rs"]));
}

#[test]
fn names_the_title_and_the_description_are_checked_too() {
    let fx = with_env();
    let file = json!([{ "path": format!("{PASSWORD}.rs"), "before": null, "after": "a\n" }]);
    assert_eq!(check(&fx, &file, "Fix", "Text"), json!([A_NAME]));
    let title = format!("Use {PASSWORD}");
    assert_eq!(check(&fx, &json!([]), &title, "Text"), json!([THE_TITLE]));
    assert_eq!(check(&fx, &json!([]), "Fix", &key()), json!([THE_TEXT]));
}

/// What the user reads is what counts.
#[test]
fn a_text_is_checked_as_it_is_read() {
    let fx = with_env();
    let (start, end) = PASSWORD.split_at(7);
    let split = format!("{start}\u{200b}{end}");
    let files = json!([{ "path": "a.rs", "before": null, "after": split }]);
    let found = json!(["a.rs", THE_TITLE, THE_TEXT]);
    assert_eq!(check(&fx, &files, &split, &split), found);
}

/// Without the values to look for, nothing was checked.
#[test]
fn an_env_file_that_cant_be_read_is_an_error() {
    let fx = fixture();
    std::fs::create_dir(fx.repo.join(".env")).unwrap();
    let params = json!({ "files": [], "title": "", "text": "" });
    assert_eq!(fx.call("review/secrets", &params), Err(REVIEW_ERROR));
}
