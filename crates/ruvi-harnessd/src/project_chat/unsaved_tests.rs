//! Tests for messages that are only in memory.

use std::path::Path;

use super::*;
use crate::project_chat::PROJECT_CHAT;

fn block(number: usize, text: &str, at: u64) -> Block {
    Block {
        writer: "a".to_owned(),
        block: u64::try_from(number).unwrap(),
        kind: "user".to_owned(),
        text: text.to_owned(),
        names: None,
        at: Some(at),
    }
}

fn key() -> ChatKey {
    ChatKey::new(Path::new("/work/project"), PROJECT_CHAT).unwrap()
}

#[test]
fn a_message_that_changed_is_there_once() {
    let unsaved = Unsaved::default();
    unsaved.save(&key(), vec![block(1, "a", 1), block(2, "b", 2)]);
    unsaved.save(&key(), vec![block(1, "ab", 9)]);
    assert_eq!(unsaved.all(&key()), [block(1, "ab", 1), block(2, "b", 2)]);
}

#[test]
fn pages_give_every_message_once() {
    let unsaved = Unsaved::default();
    let all: Vec<Block> = (0..=PAGE).map(|n| block(n, "x", 1)).collect();
    unsaved.save(&key(), all.clone());
    let first = unsaved.read(&key(), 0);
    let second = unsaved.read(&key(), first.next.unwrap());
    assert_eq!(second.next, None);
    assert_eq!([first.blocks, second.blocks].concat(), all);
}

#[test]
fn only_the_newest_stay_and_old_ones_go() {
    let unsaved = Unsaved::default();
    let all = (0..=MOST).map(|n| block(n, "x", 1)).collect();
    unsaved.save(&key(), all);
    let kept = unsaved.all(&key());
    assert_eq!((kept.len(), kept[0].block), (MOST, 1));
    unsaved.forget_old(1 + 24 * 60 * 60);
    assert_eq!(unsaved.all(&key()), []);
}
