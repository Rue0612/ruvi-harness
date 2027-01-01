//! Tests for what a new conversation hears.

use super::*;

fn block(kind: &str, text: &str) -> Block {
    Block {
        writer: "a".to_owned(),
        block: 1,
        kind: kind.to_owned(),
        text: text.to_owned(),
        names: None,
        at: None,
    }
}

#[test]
fn it_gets_what_was_said_and_nothing_that_was_read() {
    let blocks = [
        block("user", "where is the parser?"),
        block("thought", "hmm"),
        block("tool", "read_slice src/parser.rs"),
        block("agent", "In `src/parser.rs`."),
        block("user", "who works on it?"),
    ];
    let state = ["- agent one-1 (one) works".to_owned()];
    let told = tell(&state, &blocks, "who works on it?", false);
    assert!(told.contains(&state[0]));
    let messages = told.split_once(MESSAGES).unwrap().1;
    assert_eq!(
        messages.trim(),
        "{\"from\":\"user\",\"text\":\"where is the parser?\"}\n\
         {\"from\":\"agent\",\"text\":\"In `src/parser.rs`.\"}"
    );
}

/// An earlier message with the same words was answered, and stays.
#[test]
fn only_the_message_being_sent_is_left_out() {
    let blocks = [
        block("user", "go on"),
        block("agent", "done"),
        block("user", "go on"),
    ];
    assert_eq!(last_messages(&blocks, "go on").len(), 2);
    assert_eq!(last_messages(&blocks[..2], "go on").len(), 2);
}

#[test]
fn the_newest_messages_come_first_when_not_all_fit() {
    let long = "x".repeat(MESSAGES_BYTES / 3);
    let mut blocks = vec![block("user", "first")];
    blocks.extend((0..4).map(|_| block("agent", &long)));
    let last = last_messages(&blocks, "new");
    assert_eq!(last.len(), 2);
    assert!(last.iter().all(|line| line.contains(&long)));
}

#[test]
fn a_first_message_hears_of_no_older_ones() {
    let told = tell(&[], &[block("user", "hello")], "hello", false);
    assert!(told.contains(WHO) && !told.contains(MESSAGES));
    assert!(!told.contains("propose_team"), "there are no teams");
    assert!(tell(&[], &[], "hello", true).contains("`propose_team`"));
}
