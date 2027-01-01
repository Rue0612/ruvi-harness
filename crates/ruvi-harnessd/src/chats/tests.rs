//! Tests for the saved chats.

use std::fs::Permissions;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt, symlink};

use collective::private_fs::{PRIVATE_DIR_MODE, PRIVATE_FILE_MODE};

use super::messages::{Block, Page};
use super::*;

const REPO: &str = "/work/project";
const PERMISSION_BITS: u32 = 0o777;
/// Longer than any test takes, in days.
pub(super) const LONG: u32 = 30;

pub(super) struct Fixture {
    pub(super) dir: tempfile::TempDir,
    pub(super) chats: Chats,
}

pub(super) fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let chats = Chats::new(dir.path());
    Fixture { dir, chats }
}

pub(super) fn key(id: &str) -> ChatKey {
    ChatKey::new(Path::new(REPO), id).unwrap()
}

impl Fixture {
    /// Keeps a chat used `days` ago, as an agent that ended leaves it.
    pub(super) fn chat(&self, id: &str, days: u64) -> ChatKey {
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
            why_unread: WhyUnread::default(),
            memory: 0,
            works_for: WorksFor::default(),
            plan_task: None,
            talk: Talk::default(),
            opened: None,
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
        at: None,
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
    fx.chats.tidy_all(LONG, |_| false).unwrap();
    assert_eq!(fx.ids(), ["claude-1", "claude-3"]);
    drop(hold);
    fx.chats.tidy_all(LONG, |_| false).unwrap();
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
    fx.chats.tidy_all(LONG, |_| false).unwrap();
    assert!(fx.chats.dir(&new).exists());
    assert!(!fx.chats.dir(&empty).exists());
    assert!(!fx.chats.dir(&key("claude-3")).exists());
    fx.chats.tidy_all(0, |_| false).unwrap();
    assert!(!fx.chats.dir(&new).exists());
}

/// Nobody can delete a chat that is not listed, so its time runs too.
#[test]
fn a_damaged_chat_goes_in_time() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    fs::write(fx.chats.dir(&key).join(CHAT_FILE), "{").unwrap();
    assert_eq!(fx.ids(), [] as [&str; 0]);
    fx.chats.tidy_all(LONG, |_| false).unwrap();
    assert!(fx.chats.dir(&key).exists());
    fx.chats.tidy_all(0, |_| false).unwrap();
    assert!(!fx.chats.dir(&key).exists());
}

/// Paginates `chats` from offset zero using `read_page`, returning all blocks,
/// page count, and total bytes read from disk.
fn paginate_all(chats: &Chats, key: &ChatKey) -> (Vec<Block>, usize, u64) {
    let before = chats.read_bytes();
    let (mut from, mut revision, mut out, mut pages) = (Some(0usize), None, Vec::new(), 0usize);
    while let Some(start) = from {
        let res = chats.read_page(key, start, revision).unwrap();
        assert!(!res.reset, "unexpected reset without concurrent writes");
        let wire_bytes = serde_json::to_vec(&res).unwrap().len();
        assert!(wire_bytes < crate::connection::MAX_DAEMON_LINE_BYTES / 2);
        if let Some(next) = res.page.next {
            assert!(next > start, "cursor must advance monotonically");
            assert!(
                res.revision.is_some(),
                "multi-page read must carry revision"
            );
        }
        revision = res.revision.or(revision);
        out.extend(res.page.blocks);
        from = res.page.next;
        pages += 1;
    }
    let bytes_read = chats.read_bytes() - before;
    (out, pages, bytes_read)
}

/// Paginating a compacted multi-page log reads `O(file_size)` total bytes
/// (including after a daemon restart), and repeated block updates compact
/// `messages.jsonl` while preserving order, `MAX_BLOCKS`, and `PAGE_BYTES`.
#[test]
fn compacted_log_paginates_in_linear_bytes_and_survives_restart() {
    const TOTAL_BLOCKS: u64 = 2005;
    const UPDATED_BLOCKS: u64 = 600;
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    let payload = "a".repeat(4 * 1024);

    // Save 2005 distinct blocks, then repeatedly update existing keys to force
    // compaction during `save`.
    let initial: Vec<Block> = (1..=TOTAL_BLOCKS)
        .map(|n| block("w", n, &payload))
        .collect();
    fx.chats.save(&key, &initial).unwrap();
    let updates: Vec<Block> = (6..6 + UPDATED_BLOCKS)
        .map(|n| block("w", n, &format!("updated-{n}-{payload}")))
        .collect();
    fx.chats.save(&key, &updates).unwrap();

    let dir = fx.chats.dir(&key);
    let log_path = dir.join("messages.jsonl");
    assert_eq!(mode(&log_path), PRIVATE_FILE_MODE);
    assert_eq!(mode(&dir.join("messages.compact")), PRIVATE_FILE_MODE);

    let line_count = fs::read_to_string(&log_path).unwrap().matches('\n').count();
    assert_eq!(
        line_count, 2000,
        "compaction must bound messages.jsonl to MAX_BLOCKS"
    );

    let file_size = fs::metadata(&log_path).unwrap().len();
    let (blocks, pages, bytes_read) = paginate_all(&fx.chats, &key);
    assert!(pages >= 5, "expected multiple pages, got {pages}");
    assert_eq!(blocks.len(), 2000);
    let ids: Vec<u64> = blocks.iter().map(|b| b.block).collect();
    assert_eq!(ids, (6..=TOTAL_BLOCKS).collect::<Vec<_>>());
    assert!(blocks[0].text.starts_with("updated-6-"));
    assert_eq!(
        blocks[usize::try_from(UPDATED_BLOCKS).unwrap()].text,
        payload
    );

    // O(file_size): each page reads only its own 1 MiB slice plus a small
    // buffer overshoot. Full-file re-reads would read `pages * file_size`.
    let max_expected = file_size + (pages as u64) * 64 * 1024;
    assert!(
        bytes_read <= max_expected && bytes_read < file_size * 2,
        "expected O(file_size) reads: bytes_read={bytes_read}, file_size={file_size}, pages={pages}"
    );

    // Simulated daemon restart: a brand-new `Chats` instance must recognize
    // the already-compacted file and paginate in O(file_size) without
    // re-compacting.
    let restarted = Chats::new(fx.dir.path());
    let (again, again_pages, again_bytes) = paginate_all(&restarted, &key);
    assert_eq!(again, blocks);
    assert_eq!(again_pages, pages);
    assert!(
        again_bytes <= max_expected && again_bytes < file_size * 2,
        "restarted daemon re-read too many bytes: {again_bytes} vs file_size={file_size}"
    );
}

#[test]
fn saving_an_unrelated_chat_does_not_wait_for_staged_delete() {
    use std::sync::mpsc;
    use std::thread;

    let fx = fixture();
    let chat_a = fx.chat("claude-1", 0);
    let chat_b = fx.chat("claude-2", 0);
    let mem_a = fx.chats.memory_dir(&chat_a, 0).join("nested/deep");
    fs::create_dir_all(&mem_a).unwrap();
    for i in 0..32 {
        fs::write(mem_a.join(format!("item-{i}.txt")), "data").unwrap();
    }

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    fx.chats.set_before_remove(Some(Arc::new(move |staged| {
        entered_tx.send(staged.to_path_buf()).unwrap();
        release_rx.lock().unwrap().recv().unwrap();
    })));

    let chats_for_delete = fx.chats.clone();
    let hold_a = fx.chats.hold(&chat_a).unwrap();
    let deleter = thread::spawn(move || chats_for_delete.delete(&hold_a));

    // Wait until chat A has renamed its directory and is blocked outside all locks.
    let staged = entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(staged.exists());
    assert!(!fx.chats.dir(&chat_a).exists());
    assert_eq!(fx.ids(), ["claude-2"]);

    // Chat B must save and update metadata immediately without waiting for chat A.
    assert!(
        fx.chats
            .save(&chat_b, &[block("a", 1, "unblocked")])
            .unwrap()
    );
    fx.chats
        .change(&chat_b, |chat| {
            chat.title = Some("still responsive".to_owned());
        })
        .unwrap();

    // Release chat A's deletion and verify cleanup completes cleanly.
    release_tx.send(()).unwrap();
    deleter.join().unwrap().unwrap();
    fx.chats.set_before_remove(None);
    assert!(!staged.exists());
    let read = fx.chats.read(&chat_b, 0).unwrap();
    assert_eq!(read.blocks.len(), 1);
    assert_eq!(read.blocks[0].text, "unblocked");
}

#[test]
fn leftover_staged_delete_is_hidden_and_swept_without_following_symlinks() {
    const NO_RIGHTS: u32 = 0o000;
    let fx = fixture();
    let live = fx.chat("claude-1", 0);
    let outside = fx.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file"), "mine").unwrap();

    let project_dir = fx.chats.root.join(project_key(Path::new(REPO)));
    let leftover = project_dir.join(".deleting-claude-9-99999-0");
    let closed = leftover.join("memory/closed");
    fs::create_dir_all(&closed).unwrap();
    fs::write(closed.join("secret"), "x").unwrap();
    symlink(&outside, leftover.join("memory/link")).unwrap();
    // Even a valid chat.json inside .deleting-* must never be listed.
    let stale_chat = Chat {
        id: "claude-9".to_owned(),
        backend: "claude".to_owned(),
        session_id: "s-9".to_owned(),
        title: Some("stale".to_owned()),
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
    fs::write(
        leftover.join(CHAT_FILE),
        serde_json::to_vec(&stale_chat).unwrap(),
    )
    .unwrap();
    fs::set_permissions(&closed, Permissions::from_mode(NO_RIGHTS)).unwrap();

    assert_eq!(fx.ids(), ["claude-1"]);
    fx.chats.tidy_all(LONG, |_| false).unwrap();
    assert!(!leftover.exists());
    assert!(fx.chats.dir(&live).exists());
    assert_eq!(fs::read_to_string(outside.join("file")).unwrap(), "mine");
}

#[test]
fn dropped_per_chat_locks_are_pruned() {
    let fx = fixture();
    for i in 1..=16 {
        let key = fx.chat(&format!("claude-{i}"), 0);
        assert!(fx.chats.save(&key, &[block("a", 1, "hi")]).unwrap());
    }
    assert!(lock(&fx.chats.locks).len() <= 1);
}

/// In a sandbox every start has the same process number.
#[test]
fn what_a_crash_left_does_not_block_a_delete() {
    let fx = fixture();
    let key = fx.chat("claude-1", 0);
    let project_dir = fx.chats.root.join(project_key(Path::new(REPO)));
    for nonce in 0..64 {
        let left = format!(".deleting-claude-1-{}-{nonce}", std::process::id());
        fs::create_dir_all(project_dir.join(left).join("memory")).unwrap();
    }
    let hold = fx.chats.hold(&key).unwrap();
    fx.chats.delete(&hold).unwrap();
    assert!(!fx.chats.dir(&key).exists());
}
