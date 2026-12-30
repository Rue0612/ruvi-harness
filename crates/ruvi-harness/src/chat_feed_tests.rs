//! The blocks of one chat as Ruvi gets them.

use super::*;
use crate::chat_marks::Mark;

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

fn write(block: u64, text: &str) -> (String, Value) {
    (
        "chat/write".to_owned(),
        json!({ "tab": TAB, "block": block, "text": text }),
    )
}

fn complete(host: &Host, call: &Value) {
    host.complete(&json!({ "jsonrpc": "2.0", "id": call["id"], "result": null }));
}

/// Multiple stream deltas queued while an earlier RPC is in flight collapse
/// into one `chat/write` RPC with their text concatenated in arrival order.
#[tokio::test]
async fn queued_stream_writes_coalesce_into_one_rpc() {
    let (host, mut rx, feed) = feed();
    feed.show(ChatOut::Stream("Hel".to_owned()));
    let first = rx.recv().await.unwrap();
    assert_eq!(first["method"], "chat/append");

    for chunk in ["lo", ", ", "world", "!"] {
        feed.show(ChatOut::Stream(chunk.to_owned()));
    }
    complete(&host, &first);

    assert_eq!(next(&host, &mut rx).await, write(1, "lo, world!"));
    assert!(rx.try_recv().is_err(), "expected only one coalesced write");
}

/// When the drainer is idle, the first streamed write goes out immediately
/// without waiting for a timer or another chunk.
#[tokio::test]
async fn first_stream_write_sends_immediately_when_idle() {
    let (host, mut rx, feed) = feed();
    feed.show(ChatOut::Stream("a".to_owned()));
    assert_eq!(next(&host, &mut rx).await, append(1, "agent", "a"));
    tokio::task::yield_now().await;

    feed.show(ChatOut::Stream("b".to_owned()));
    let got = tokio::time::timeout(std::time::Duration::from_secs(1), next(&host, &mut rx))
        .await
        .expect("idle write should dispatch immediately");
    assert_eq!(got, write(1, "b"));
}

/// `wait_shown` queued behind a burst of stream deltas finishes after a single
/// coalesced `chat/write` round-trip rather than one round-trip per delta.
#[tokio::test]
async fn wait_shown_completes_after_one_coalesced_write_round_trip() {
    let (host, mut rx, feed) = feed();
    feed.show(ChatOut::Stream("start:".to_owned()));
    let first = rx.recv().await.unwrap();
    assert_eq!(first["method"], "chat/append");

    let mut expected = String::new();
    for i in 0..50 {
        let chunk = format!("{i},");
        expected.push_str(&chunk);
        feed.show(ChatOut::Stream(chunk));
    }

    let waiter = {
        let feed = feed.clone();
        tokio::task::spawn_blocking(move || feed.wait_shown())
    };
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    complete(&host, &first);

    let coalesced = rx.recv().await.unwrap();
    assert_eq!(
        (
            coalesced["method"].as_str().unwrap().to_owned(),
            coalesced["params"].clone(),
        ),
        write(1, &expected)
    );
    assert!(
        !waiter.is_finished(),
        "wait_shown must wait until Ruvi answers the coalesced write"
    );

    complete(&host, &coalesced);
    tokio::time::timeout(std::time::Duration::from_secs(2), waiter)
        .await
        .expect("wait_shown should complete after one coalesced write")
        .unwrap();
    assert!(rx.try_recv().is_err(), "expected no extra chat/write RPCs");
}

/// Interleaving `ChatOut::Block`, `update`, `settle`, or a `BLOCK_CHARS`
/// rollover stops coalescing at the exact boundary and preserves FIFO order.
#[tokio::test]
async fn non_write_calls_and_block_rollover_stop_coalescing_in_fifo_order() {
    let (host, mut rx, feed) = feed();
    let perm = feed.wait(ChatBlockKind::Permission, "ask", None);
    assert_eq!(next(&host, &mut rx).await, append(1, "permission", "ask"));
    assert_eq!(next(&host, &mut rx).await, pending(&[1]));

    feed.show(ChatOut::Stream("s0".to_owned()));
    let hold = rx.recv().await.unwrap();
    assert_eq!(hold["method"], "chat/append");

    feed.show(ChatOut::Stream("a".to_owned()));
    feed.show(ChatOut::Stream("b".to_owned()));
    feed.update(perm, "ask\nok");
    feed.show(ChatOut::Stream("c".to_owned()));
    feed.show(ChatOut::Stream("d".to_owned()));
    feed.settle(perm);
    feed.show(ChatOut::Stream("e".to_owned()));
    feed.show(ChatOut::Stream("f".to_owned()));
    feed.show(ChatOut::Block(ChatBlockKind::Notice, "mid".to_owned()));

    let near_limit = "x".repeat(BLOCK_CHARS - 2);
    feed.show(ChatOut::Stream(near_limit.clone()));
    for chunk in ["1", "2", "3", "4"] {
        feed.show(ChatOut::Stream(chunk.to_owned()));
    }
    complete(&host, &hold);

    assert_eq!(next(&host, &mut rx).await, write(2, "ab"));
    assert_eq!(
        next(&host, &mut rx).await,
        (
            "chat/update".to_owned(),
            json!({ "tab": TAB, "block": perm, "text": "ask\nok" }),
        )
    );
    assert_eq!(next(&host, &mut rx).await, write(2, "cd"));
    assert_eq!(next(&host, &mut rx).await, pending(&[]));
    assert_eq!(next(&host, &mut rx).await, write(2, "ef"));
    assert_eq!(next(&host, &mut rx).await, append(3, "notice", "mid"));
    assert_eq!(next(&host, &mut rx).await, append(4, "agent", &near_limit));
    assert_eq!(next(&host, &mut rx).await, write(4, "12"));
    assert_eq!(next(&host, &mut rx).await, append(5, "agent", "3"));
    assert_eq!(next(&host, &mut rx).await, write(5, "4"));
    assert!(rx.try_recv().is_err());
}

/// A 500-delta burst queued under simulated host reply latency collapses from
/// 500 `chat/write` RPCs down to 1 while delivering every character intact.
#[tokio::test]
async fn burst_of_500_deltas_collapses_into_one_chat_write_rpc() {
    const BURST: usize = 500;
    const HOST_LATENCY: std::time::Duration = std::time::Duration::from_millis(1);

    let (host, mut rx, feed) = feed();
    feed.show(ChatOut::Stream("head".to_owned()));
    let first = rx.recv().await.unwrap();
    assert_eq!(first["method"], "chat/append");

    for _ in 0..BURST {
        feed.show(ChatOut::Stream("d".to_owned()));
    }

    let waiter = {
        let feed = feed.clone();
        tokio::task::spawn_blocking(move || feed.wait_shown())
    };
    tokio::time::sleep(HOST_LATENCY).await;
    complete(&host, &first);

    let mut write_rpcs = 0usize;
    let mut written = String::new();
    while let Ok(Some(call)) =
        tokio::time::timeout(std::time::Duration::from_millis(50), rx.recv()).await
    {
        if call["method"] == "chat/write" {
            write_rpcs += 1;
            written.push_str(call["params"]["text"].as_str().unwrap());
        }
        tokio::time::sleep(HOST_LATENCY).await;
        complete(&host, &call);
        if waiter.is_finished() {
            break;
        }
    }

    tokio::time::timeout(std::time::Duration::from_secs(2), waiter)
        .await
        .expect("wait_shown should finish after coalesced burst")
        .unwrap();
    assert_eq!(write_rpcs, 1, "expected {BURST} deltas to coalesce into 1");
    assert_eq!(written.len(), BURST);
    assert_eq!(written, "d".repeat(BURST));
}
