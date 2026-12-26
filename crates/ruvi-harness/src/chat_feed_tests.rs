//! The blocks of one chat as Ruvi gets them.

use super::*;

const TAB: u64 = 1;

/// The next call to Ruvi, answered: its method and parameters.
async fn next(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>) -> (String, Value) {
    let call = rx.recv().await.unwrap();
    host.complete(&json!({ "jsonrpc": "2.0", "id": call["id"], "result": null }));
    let method = call["method"].as_str().unwrap().to_owned();
    (method, call["params"].clone())
}

fn feed() -> (Host, mpsc::UnboundedReceiver<Value>, Feed) {
    let (tx, rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let feed = Feed::new(host.clone(), TAB, News::default());
    (host, rx, feed)
}

fn append(id: u64, kind: &str, text: &str) -> (String, Value) {
    let blocks = json!([{ "id": id, "kind": kind, "text": text }]);
    (
        "chat/append".to_owned(),
        json!({ "tab": TAB, "blocks": blocks }),
    )
}

fn pending(blocks: &[u64]) -> (String, Value) {
    (
        "chat/pending".to_owned(),
        json!({ "tab": TAB, "blocks": blocks }),
    )
}

/// The agent's text streams into one block until another block comes.
#[tokio::test]
async fn text_streams_into_one_block() {
    let (host, mut rx, feed) = feed();
    feed.show(ChatOut::Stream("Hel".to_owned()));
    feed.show(ChatOut::Stream("lo".to_owned()));
    feed.show(ChatOut::Block(ChatBlockKind::Notice, "n".to_owned()));
    feed.show(ChatOut::Stream("more".to_owned()));
    assert_eq!(next(&host, &mut rx).await, append(1, "agent", "Hel"));
    let write = json!({ "tab": TAB, "block": 1, "text": "lo" });
    assert_eq!(next(&host, &mut rx).await, ("chat/write".to_owned(), write));
    assert_eq!(next(&host, &mut rx).await, append(2, "notice", "n"));
    assert_eq!(next(&host, &mut rx).await, append(3, "agent", "more"));
}

/// Ruvi refuses a block that is too long, so a long reply goes on in a new
/// one and nothing of it is lost.
#[tokio::test]
async fn a_long_reply_goes_on_in_a_new_block() {
    let (host, mut rx, feed) = feed();
    let long = "é".repeat(BLOCK_CHARS);
    feed.show(ChatOut::Stream("a".to_owned()));
    feed.show(ChatOut::Stream(long));
    assert_eq!(next(&host, &mut rx).await, append(1, "agent", "a"));
    let (_, write) = next(&host, &mut rx).await;
    let written = write["text"].as_str().unwrap().chars().count();
    assert_eq!(written, BLOCK_CHARS - 1);
    assert_eq!(next(&host, &mut rx).await, append(2, "agent", "é"));
}

/// What waits is sent whole at each change, and only then.
#[tokio::test]
async fn waiting_blocks_are_sent_when_they_change() {
    let (host, mut rx, feed) = feed();
    let review = feed.wait(ChatBlockKind::Review, "r", Some(Opens::Review(5)));
    let failed = feed.wait(ChatBlockKind::TurnMeta, "f", Some(Opens::FailedTurn));
    assert_eq!(next(&host, &mut rx).await, append(1, "review", "r"));
    assert_eq!(next(&host, &mut rx).await, pending(&[1]));
    assert_eq!(next(&host, &mut rx).await, append(2, "turn_meta", "f"));
    assert_eq!(next(&host, &mut rx).await, pending(&[1, 2]));
    feed.settle_failed_turns();
    assert_eq!(next(&host, &mut rx).await, pending(&[1]));
    feed.settle(failed);
    feed.settle(review);
    assert_eq!(next(&host, &mut rx).await, pending(&[]));
    assert_eq!(feed.opens(review), Some(Opens::Review(5)));
}

/// Ruvi drops its oldest blocks and refuses a list that names one of them.
#[tokio::test]
async fn blocks_ruvi_dropped_wait_no_more() {
    let (_host, _rx, feed) = feed();
    let first = feed.wait(ChatBlockKind::Review, "r", Some(Opens::Review(5)));
    let note = || ChatOut::Block(ChatBlockKind::Notice, String::new());
    for _ in 1..KEPT_BLOCKS {
        feed.show(note());
    }
    assert!(feed.lock().waiting.contains(&first));
    feed.show(note());
    assert_eq!(feed.lock().waiting.len(), 0);
    assert_eq!(feed.opens(first), None);
}

/// The agent picks the words of a tool line, so they open a file only
/// inside its worktree.
#[test]
fn a_tool_line_names_only_files_of_the_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, secret) = (dir.path().join("wt"), dir.path().join("secret"));
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    std::fs::write(worktree.join("src/lib.rs"), "").unwrap();
    std::fs::write(&secret, "").unwrap();
    std::os::unix::fs::symlink(&secret, worktree.join("link")).unwrap();
    let file = worktree.canonicalize().unwrap().join("src/lib.rs");
    let named = |words: &str| named_file(&worktree, words);
    assert_eq!(named("src/lib.rs"), Some(file.clone()));
    assert_eq!(named(&file.display().to_string()), Some(file));
    for words in ["", "src", "ls -la", "../secret", "link", "src/gone.rs"] {
        assert_eq!(named(words), None, "{words}");
    }
    assert_eq!(named(&secret.display().to_string()), None);
}

/// A marked block is what the user sees in it now, and only the agent's
/// newest text is its last message.
#[tokio::test]
async fn marked_blocks_carry_what_the_chat_shows() {
    let (_host, _rx, feed) = feed();
    feed.show(ChatOut::Stream("old".to_owned()));
    let asked = feed.wait(ChatBlockKind::Permission, "ask", None);
    feed.update(asked, "ask\nallowed once");
    feed.show(ChatOut::Stream("Hel".to_owned()));
    feed.show(ChatOut::Stream("lo".to_owned()));
    feed.show(ChatOut::Tool {
        text: "Edit a.rs".to_owned(),
        names: "a.rs".to_owned(),
    });
    let mark = |kind, text: &str, last| Mark {
        kind,
        text: text.to_owned(),
        words: None,
        last,
    };
    let tool = Mark {
        words: Some("a.rs".to_owned()),
        ..mark(ChatBlockKind::Tool, "Edit a.rs", false)
    };
    assert_eq!(
        feed.marked(&[1, 2, 3, 4, 99]),
        [
            mark(ChatBlockKind::Agent, "old", false),
            mark(ChatBlockKind::Permission, "ask\nallowed once", false),
            mark(ChatBlockKind::Agent, "Hello", true),
            tool,
        ]
    );
}

#[tokio::test]
async fn a_question_with_no_answer_waits_again_in_its_block() {
    let (host, _rx) = {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (Host::new(tx), rx)
    };
    let feed = Feed::new(host, TAB, News::default());
    let old = feed.put(ChatBlockKind::Permission, "Allow shell? ls");
    assert_eq!(feed.ask("Allow shell? ls"), old);
    assert_ne!(feed.ask("Allow shell? ls"), old, "that one waits already");
    feed.settle(old);
    feed.update(old, "Allow shell? ls\nYou denied it.");
    assert_ne!(feed.ask("Allow shell? ls"), old, "that one was answered");
}
