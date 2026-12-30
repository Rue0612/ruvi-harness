//! Tests for the messages of the project's chat that expire.

use super::super::tests::{LONG, fixture};
use super::*;
use crate::chats::now;

fn block(number: u64, text: &str, days: Option<u64>) -> Block {
    Block {
        writer: "a".to_owned(),
        block: number,
        kind: "user".to_owned(),
        text: text.to_owned(),
        names: None,
        at: days.map(|days| now() - days * DAY.as_secs()),
    }
}

fn texts(chats: &Chats, key: &ChatKey) -> Vec<String> {
    let blocks = chats.all_blocks(key).unwrap().into_iter();
    blocks.map(|block| block.text).collect()
}

#[test]
fn an_old_message_goes_and_the_chat_stays() {
    let fx = fixture();
    let key = fx.chat(PROJECT_CHAT, 0);
    let old = u64::from(LONG) + 1;
    let said = [block(1, "old", Some(old)), block(2, "new", Some(1))];
    fx.chats.save(&key, &said).unwrap();
    fx.chats.forget_old(&key, LONG, now()).unwrap();
    assert_eq!(texts(&fx.chats, &key), ["new"]);
    let file = fx.dir.path().join("chats").join(&key.project);
    let file = file.join(PROJECT_CHAT).join("messages.jsonl");
    let text = std::fs::read_to_string(file).unwrap();
    assert!(!text.contains("old"), "{text}");
}

/// A Ruvi that opens the chat may write a message again.
#[test]
fn a_message_that_changed_keeps_its_first_time() {
    let fx = fixture();
    let key = fx.chat(PROJECT_CHAT, 0);
    let old = u64::from(LONG) + 1;
    fx.chats.save(&key, &[block(1, "a", Some(old))]).unwrap();
    fx.chats.save(&key, &[block(1, "ab", Some(0))]).unwrap();
    fx.chats.forget_old(&key, LONG, now()).unwrap();
    assert_eq!(texts(&fx.chats, &key), [] as [String; 0]);
}

#[test]
fn only_project_chats_are_listed() {
    let fx = fixture();
    fx.chat("claude-1", 0);
    assert_eq!(fx.chats.project_chats(), []);
    let key = fx.chat(PROJECT_CHAT, 0);
    assert_eq!(fx.chats.project_chats(), [key]);
}
