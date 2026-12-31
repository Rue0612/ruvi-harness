//! Tests for reading a chat's log while it changes.

use super::*;
use crate::chats::{Chat, Talk, WhyUnread, WorksFor, now};

const PAGES_OF: u64 = 60;

fn block(number: u64, text: &str) -> Block {
    Block {
        writer: "a".to_owned(),
        block: number,
        kind: "user".to_owned(),
        text: text.to_owned(),
        names: None,
        at: None,
    }
}

/// A saved chat without a message.
fn chat() -> (tempfile::TempDir, Chats, ChatKey) {
    let dir = tempfile::tempdir().unwrap();
    let chats = Chats::new(dir.path());
    let key = ChatKey::new(Path::new("/work/project"), "claude-1").unwrap();
    let chat = Chat {
        id: "claude-1".to_owned(),
        backend: "claude".to_owned(),
        session_id: "s-1".to_owned(),
        title: Some("chat".to_owned()),
        last_used: now(),
        remade: false,
        reviewed: None,
        reviewed_test: false,
        model: None,
        unread: false,
        why_unread: WhyUnread::default(),
        memory: 0,
        works_for: WorksFor::default(),
        plan_task: None,
        talk: Talk::default(),
        opened: None,
    };
    chats.store(&chats.hold(&key).unwrap(), &chat).unwrap();
    (dir, chats, key)
}

/// Blocks enough for more than one page.
fn long() -> Vec<Block> {
    let text = "z".repeat(32 * 1024);
    (1..=PAGES_OF).map(|n| block(n, &text)).collect()
}

#[test]
fn a_chat_written_while_it_is_read_goes_on_to_its_end() {
    let (_dir, chats, key) = chat();
    chats.save(&key, &long()).unwrap();
    let first = chats.read_page(&key, 0, None).unwrap();
    let next = first.page.next.unwrap();

    chats.save(&key, &[block(PAGES_OF + 1, "new")]).unwrap();

    let second = chats.read_page(&key, next, first.revision).unwrap();
    assert!(!second.reset);
    assert_eq!(second.page.blocks.last().unwrap().text, "new");
}

#[test]
fn a_rewritten_log_starts_the_read_again() {
    let (_dir, chats, key) = chat();
    chats.save(&key, &long()).unwrap();
    let first = chats.read_page(&key, 0, None).unwrap();
    let next = first.page.next.unwrap();

    // Another reader from the start compacts the changed log.
    chats.save(&key, &[block(1, "changed")]).unwrap();
    chats.read_page(&key, 0, None).unwrap();

    let stale = chats.read_page(&key, next, first.revision).unwrap();
    assert!(stale.reset);
    assert_eq!(stale.page.blocks, []);
}

#[test]
fn a_failed_compaction_blocks_neither_saving_nor_opening() {
    let (_dir, chats, key) = chat();
    // Replace the chat directory with a symlink to the real directory: append
    // and read still follow it, while the atomic private writer refuses to
    // write into a symlink parent directory.
    let chat_dir = chats.dir(&key);
    let real_dir = chat_dir.with_file_name("real-chat-dir");
    fs::rename(&chat_dir, &real_dir).unwrap();
    std::os::unix::fs::symlink(&real_dir, &chat_dir).unwrap();
    let many: Vec<Block> = (1..=(MAX_BLOCKS + COMPACT_SLACK) as u64)
        .map(|n| block(n, "x"))
        .collect();

    assert!(chats.save(&key, &many).unwrap());
    let page = chats.read_page(&key, 0, None).unwrap().page;
    assert_eq!(page.blocks.len(), many.len());
}

#[test]
fn a_compaction_without_its_note_still_opens() {
    let (_dir, chats, key) = chat();
    // A directory at the target path causes rename to fail when writing the note.
    fs::create_dir(chats.dir(&key).join(COMPACT_META_FILE)).unwrap();
    chats
        .save(&key, &[block(1, "one"), block(1, "two")])
        .unwrap();

    let page = chats.read_page(&key, 0, None).unwrap().page;
    assert_eq!(page.blocks, [block(1, "two")]);
}

/// A log as the daemon before compaction left it: repeated blocks, no note,
/// and half a line from a daemon that stopped.
#[test]
fn a_chat_saved_before_compaction_still_opens() {
    let (_dir, chats, key) = chat();
    let old = concat!(
        r#"{"writer":"a","block":1,"kind":"user","text":"hi"}"#,
        "\n",
        r#"{"writer":"a","block":2,"kind":"agent","text":"wor"}"#,
        "\n",
        r#"{"writer":"a","block":2,"kind":"agent","text":"work done","names":"src"}"#,
        "\n",
        r#"{"writer":"a","block":3,"#,
    );
    fs::write(chats.dir(&key).join(MESSAGES_FILE), old).unwrap();

    let page = chats.read(&key, 0).unwrap();
    let texts: Vec<&str> = page.blocks.iter().map(|b| b.text.as_str()).collect();
    assert_eq!(texts, ["hi", "work done"]);
}
