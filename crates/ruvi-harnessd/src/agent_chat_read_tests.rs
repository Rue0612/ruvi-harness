//! Tests for the `chat_read` tool and its per-agent store.

use super::*;

fn message(name: &str, text: &str) -> MarkedMessage {
    MarkedMessage {
        name: name.to_owned(),
        text: text.to_owned(),
    }
}

/// The agent reads a message by its number, under the harness's name for it.
#[test]
fn a_marked_message_is_read_by_its_number() {
    let store = MarkedMessages::default();
    store.replace(vec![
        message("your last message in this chat", "Done.\nTests pass."),
        message("a review of your work", "Review 1"),
    ]);
    assert_eq!(
        store.answer(&json!({ "message": 1 })).unwrap(),
        "1. your last message in this chat\nDone.\nTests pass."
    );
    assert_eq!(
        store.answer(&json!({ "message": 2 })).unwrap(),
        "2. a review of your work\nReview 1"
    );
}

/// Anything but the number of a marked message is refused.
#[test]
fn other_numbers_and_arguments_are_refused() {
    let store = MarkedMessages::default();
    store.replace(vec![message("a note", "n")]);
    for message in [json!(0), json!(2), json!(u64::MAX)] {
        let refused = store.answer(&json!({ "message": message })).unwrap_err();
        assert_eq!(refused, "chat_read: the user marked 1 message(s) this turn");
    }
    for arguments in [
        json!({}),
        json!({ "message": "1" }),
        json!({ "message": -1 }),
    ] {
        let refused = store.answer(&arguments).unwrap_err();
        assert_eq!(refused, "chat_read: `message` must be a number from 1");
    }
}

/// A turn sees only its own marks, never those of the turn before.
#[test]
fn the_next_turn_forgets_the_marks() {
    let store = MarkedMessages::default();
    store.replace(vec![message("a note", "n")]);
    store.replace(Vec::new());
    let refused = store.answer(&json!({ "message": 1 })).unwrap_err();
    assert_eq!(refused, "chat_read: the user marked 0 message(s) this turn");
}
