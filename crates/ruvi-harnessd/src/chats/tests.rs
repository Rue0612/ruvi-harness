//! Tests for the saved chats.

use std::os::unix::fs::symlink;

use collective::private_fs::PRIVATE_FILE_MODE;

use super::messages::{Block, Page};
use super::*;

const REPO: &str = "/work/project";
const PERMISSION_BITS: u32 = 0o777;
/// Longer than any test takes, in days.
const LONG: u32 = 30;

struct Fixture {
    dir: tempfile::TempDir,
    chats: Chats,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let chats = Chats::new(dir.path());
    Fixture { dir, chats }
}

fn key(id: &str) -> ChatKey {
    ChatKey::new(Path::new(REPO), id).unwrap()
}

impl Fixture {
    /// Keeps a chat used `days` ago, as an agent that ended leaves it.
    fn chat(&self, id: &str, days: u64) -> ChatKey {
        let key = key(id);
        let chat = Chat {
            id: id.to_owned(),
            backend: "claude".to_owned(),
            session_id: "s-1".to_owned(),
            title: Some(format!("chat with {id}")),
            last_used: now() - days * DAY.as_secs(),
            remade: false,
            reviewed: None,
            reviewed_test: false,
            model: None,
            unread: false,
            memory: 0,
        };
        let hold = self.chats.hold(&key).unwrap();
        self.chats.store(&hold, &chat).unwrap();
        key
    }

    fn ids(&self) -> Vec<String> {
        let chats = self.chats.list(Path::new(REPO)).unwrap();
        chats.into_iter().map(|chat| chat.id).collect()
    }
}

fn block(writer: &str, block: u64, text: &str) -> Block {
    Block {
        writer: writer.to_owned(),
        block,
        kind: "agent".to_owned(),
        text: text.to_owned(),
        names: None,
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & PERMISSION_BITS
}

#[test]
fn the_list_starts_with_the_chat_used_last_and_leaves_out_empty_ones() {
    let fx = fixture();
    fx.chat("claude-1", 2);
    fx.chat("claude-2", 0);
    fx.chat("claude-3", 1);
    let empty = fx.chat("claude-4", 0);
    fx.chats.change(&empty, |chat| chat.title = None).unwrap();
    assert_eq!(fx.ids(), ["claude-2", "claude-3", "claude-1"]);
    let other = fx.chats.list(Path::new("/work/other")).unwrap();
    assert_eq!(other, [], "chats stay in their project");
}

#[test]
fn only_the_user_can_read_a_chat() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    fx.chats.save(&key, &[block("a", 1, "hi")]).unwrap();
    let dir = fx.chats.dir(&key);
    let parents = [fx.dir.path().join(CHATS_DIR), dir.clone()];
    assert_eq!(
        parents.map(|dir| mode(&dir)),
        [PRIVATE_DIR_MODE, PRIVATE_DIR_MODE]
    );
    for name in [CHAT_FILE, "messages.jsonl"] {
        assert_eq!(mode(&dir.join(name)), PRIVATE_FILE_MODE, "{name}");
    }
}

#[test]
fn an_id_that_is_not_an_agents_names_no_chat() {
    for bad in [
        "",
        "..",
        "../claude-1",
        "claude",
        "Claude-1",
        "claude-",
        "a/b-1",
    ] {
        assert!(ChatKey::new(Path::new(REPO), bad).is_err(), "{bad}");
    }
}

#[test]
fn a_chat_has_one_holder() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    let hold = fx.chats.hold(&key).unwrap();
    assert!(matches!(fx.chats.hold(&key), Err(ChatError::InUse(_))));
    drop(hold);
    assert!(fx.chats.hold(&key).is_ok());
}

/// A block written again changes in its place; the same number in another
/// tab is another block.
#[test]
fn blocks_come_back_in_order_as_they_were_last() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    let first = [block("a", 1, "one"), block("b", 1, "two")];
    assert!(fx.chats.save(&key, &first).unwrap());
    fx.chats.save(&key, &[block("a", 1, "changed")]).unwrap();
    let blocks = vec![block("a", 1, "changed"), block("b", 1, "two")];
    let page = Page { blocks, next: None };
    assert_eq!(fx.chats.read(&key, 0).unwrap(), page);
}

#[test]
fn half_a_line_loses_only_itself() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    fx.chats.save(&key, &[block("a", 1, "one")]).unwrap();
    let path = fx.chats.dir(&key).join("messages.jsonl");
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(b"{\"writer\":\"a\",\"blo").unwrap();
    fx.chats.save(&key, &[block("a", 3, "three")]).unwrap();
    let texts = fx.chats.read(&key, 0).unwrap().blocks;
    let texts: Vec<_> = texts.iter().map(|b| b.text.as_str()).collect();
    assert_eq!(texts, ["one", "three"]);
}

/// A long chat comes in pages that each fit in one message, and only its
/// newest blocks do.
#[test]
fn a_long_chat_comes_in_pages() {
    const BLOCKS: u64 = 2003;
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    let text = "x".repeat(2 * 1024);
    let long: Vec<Block> = (1..=BLOCKS).map(|n| block("a", n, &text)).collect();
    fx.chats.save(&key, &long).unwrap();
    // One that is not read back any more stays out.
    fx.chats.save(&key, &[block("a", 1, "late")]).unwrap();
    let (mut from, mut read, mut pages) = (Some(0), Vec::new(), 0);
    while let Some(start) = from {
        let page = fx.chats.read(&key, start).unwrap();
        let bytes = serde_json::to_vec(&page).unwrap().len();
        assert!(bytes < crate::connection::MAX_DAEMON_LINE_BYTES / 2);
        read.extend(page.blocks.iter().map(|b| b.block));
        (from, pages) = (page.next, pages + 1);
    }
    assert_eq!(read, (4..=BLOCKS).collect::<Vec<_>>());
    assert!(pages > 1);
}

#[test]
fn a_deleted_chat_leaves_no_file_and_takes_no_more_blocks() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    fx.chats.save(&key, &[block("a", 1, "hi")]).unwrap();
    fs::create_dir_all(fx.chats.memory_dir(&key, 0).join("sessions")).unwrap();
    fx.chats.delete(&fx.chats.hold(&key).unwrap()).unwrap();
    assert!(!fx.chats.dir(&key).exists());
    assert!(!fx.chats.save(&key, &[block("a", 2, "late")]).unwrap());
    assert!(!fx.chats.dir(&key).exists());
    assert_eq!(fx.ids(), [] as [&str; 0]);
}

/// What one agent remembers never reaches the one that takes over.
#[test]
fn only_the_memory_in_use_stays() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    fx.chats.save(&key, &[block("a", 1, "hi")]).unwrap();
    for number in 0..3 {
        let sessions = fx.chats.memory_dir(&key, number).join("sessions");
        fs::create_dir_all(sessions).unwrap();
    }
    fx.chats.forget_other_memories(&key, 1).unwrap();
    let left = [0, 1, 2].map(|number| fx.chats.memory_dir(&key, number).exists());
    assert_eq!(left, [false, true, false]);
    assert_eq!(fx.chats.read(&key, 0).unwrap().blocks.len(), 1);
}

/// An agent can close its directories and leave links in its memory.
#[test]
fn an_agent_cannot_keep_its_memory_from_being_deleted() {
    const NO_RIGHTS: u32 = 0o000;
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    let outside = fx.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file"), "mine").unwrap();
    let closed = fx.chats.memory_dir(&key, 0).join("sessions/closed");
    fs::create_dir_all(&closed).unwrap();
    fs::write(closed.join("file"), "x").unwrap();
    symlink(&outside, fx.chats.memory_dir(&key, 0).join("sessions/link")).unwrap();
    fs::set_permissions(&closed, Permissions::from_mode(NO_RIGHTS)).unwrap();
    fx.chats.delete(&fx.chats.hold(&key).unwrap()).unwrap();
    assert!(!fx.chats.dir(&key).exists());
    assert_eq!(fs::read_to_string(outside.join("file")).unwrap(), "mine");
}

#[test]
fn chats_not_used_in_time_go_and_one_in_use_never_does() {
    let fx = fixture();
    fx.chat("claude-1", 29);
    fx.chat("claude-2", 30);
    let running = fx.chat("claude-3", 100);
    let hold = fx.chats.hold(&running).unwrap();
    fx.chats.tidy_all(LONG).unwrap();
    assert_eq!(fx.ids(), ["claude-1", "claude-3"]);
    drop(hold);
    fx.chats.tidy_all(LONG).unwrap();
    assert_eq!(fx.ids(), ["claude-1"]);
}

/// Zero days keep a chat only while its agent runs, and a chat without a
/// message is never kept.
#[test]
fn nothing_is_kept_without_days_or_without_a_message() {
    let fx = fixture();
    let (new, empty) = (fx.chat("claude-1", 0), fx.chat("claude-2", 0));
    fx.chats.change(&empty, |chat| chat.title = None).unwrap();
    fs::create_dir_all(fx.chats.memory_dir(&key("claude-3"), 0)).unwrap();
    fx.chats.tidy_all(LONG).unwrap();
    assert!(fx.chats.dir(&new).exists());
    assert!(!fx.chats.dir(&empty).exists());
    assert!(!fx.chats.dir(&key("claude-3")).exists());
    fx.chats.tidy_all(0).unwrap();
    assert!(!fx.chats.dir(&new).exists());
}

/// Nobody can delete a chat that is not listed, so its time runs too.
#[test]
fn a_damaged_chat_goes_in_time() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    fs::write(fx.chats.dir(&key).join(CHAT_FILE), "{").unwrap();
    assert_eq!(fx.ids(), [] as [&str; 0]);
    fx.chats.tidy_all(LONG).unwrap();
    assert!(fx.chats.dir(&key).exists());
    fx.chats.tidy_all(0).unwrap();
    assert!(!fx.chats.dir(&key).exists());
}
