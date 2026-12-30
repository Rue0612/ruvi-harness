//! The blocks of one turn, shown by the Ruvi that sent the message and again
//! by another.

use serde_json::{Value, json};

use super::*;
use crate::chat::Target;
use crate::chat_history::Saver;
use crate::chat_output::ChatOut;
use crate::news::News;
use crate::test_daemon::{Daemon, Ruvi, fake_calls};
use ruvi_harnessd::chats::messages::Block;

const ID: &str = "claude-1";
const KEY: &str = "00000000000000aa";

/// A tab with `target`'s chat as it was saved.
async fn open(ruvi: &Ruvi, saver: &Saver, target: &Target, tab: u64) -> Feed {
    let history = saver.read(target).await.unwrap();
    Feed::new(ruvi.host.clone(), tab, News::default()).saved(saver.clone(), target.clone(), history)
}

fn stream(feed: &Feed, text: &str) {
    feed.show(ChatOut::Stream(text.to_owned()));
}

/// All that Ruvi is asked until now, as `method: text`.
async fn calls(ruvi: &mut Ruvi, feed: &Feed) -> Vec<String> {
    let (told, mut reached) = tokio::sync::oneshot::channel();
    let feed = feed.clone();
    tokio::task::spawn_blocking(move || {
        feed.wait_shown();
        let _ = told.send(());
    });
    let mut calls = Vec::new();
    loop {
        tokio::select! {
            biased;
            (method, params) = ruvi.next(&Value::Null) => {
                let blocks = params["blocks"].as_array().cloned().unwrap_or_default();
                let texts = blocks.iter().map(|b| match b["text"].as_str() {
                    Some(text) => text.to_owned(),
                    None => b.to_string(),
                });
                let text = params["text"].as_str().map(str::to_owned);
                let texts: Vec<String> = text.into_iter().chain(texts).collect();
                calls.push(format!("{}: {}", &method["chat/".len()..], texts.join("|")));
            }
            _ = &mut reached => return calls,
        }
    }
}

/// One whole turn, with its text in pieces of `size`.
fn show_turn(chat: &Feed, size: usize) {
    let turn = chat.of_turn(KEY);
    for piece in "I look first.".as_bytes().chunks(size) {
        stream(&turn, std::str::from_utf8(piece).unwrap());
    }
    turn.show(ChatOut::Tool {
        text: "Read a.rs".to_owned(),
        names: "a.rs".to_owned(),
    });
    let ask = turn.question(1, ChatBlockKind::Permission, "Run?", true);
    turn.settle(ask);
    turn.update(ask, "Run?\nallowed once");
    stream(&turn, "Done.");
    turn.at_end();
    turn.put(ChatBlockKind::TurnMeta, "turn ended");
}

/// Whoever shows a turn gives its blocks the same names, so another Ruvi
/// changes them instead of adding its own.
#[tokio::test]
async fn a_turn_shown_again_adds_nothing() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    let target = daemon.chat(ID, "Fix it", 0);
    let saver = Saver::new(ruvi.host.clone());
    let first = open(&ruvi, &saver, &target, 1).await;
    first.show(crate::chat_output::user_text("Fix it"));
    show_turn(&first, 3);
    calls(&mut ruvi, &first).await;
    let before = saver.read(&target).await.unwrap();
    assert_eq!(before.len(), 6);

    let again = open(&ruvi, &saver, &target, 2).await;
    assert_eq!(calls(&mut ruvi, &again).await.len(), 1);
    show_turn(&again, 5);
    let shown = calls(&mut ruvi, &again).await;
    let is_new = |call: &&String| !call.starts_with("pending");
    // The question was answered, and asked again it says so until it is.
    let changed: Vec<_> = shown.iter().filter(is_new).collect();
    assert_eq!(changed, ["update: Run?", "update: Run?\nallowed once"]);
    assert_eq!(saver.read(&target).await.unwrap(), before);
}

/// The Ruvi that showed the turn was killed in the middle of a sentence.
#[tokio::test]
async fn a_text_that_was_cut_goes_on_in_its_block() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    let target = daemon.chat(ID, "Fix it", 0);
    let saver = Saver::new(ruvi.host.clone());
    let first = open(&ruvi, &saver, &target, 1).await;
    let turn = first.of_turn(KEY);
    stream(&turn, "Hel");
    turn.flush();
    first.put(ChatBlockKind::Notice, "waiting: more");
    calls(&mut ruvi, &first).await;

    let again = open(&ruvi, &saver, &target, 2).await;
    let shown = calls(&mut ruvi, &again).await;
    assert_eq!(shown, ["append: Hel|waiting: more"]);
    let turn = again.of_turn(KEY);
    for piece in ["He", "llo", " you"] {
        stream(&turn, piece);
    }
    let shown = calls(&mut ruvi, &again).await;
    assert_eq!(shown, ["write: lo you"]);
    turn.at_end();
    turn.put(ChatBlockKind::TurnMeta, "turn ended");
    let texts = saver.read(&target).await.unwrap();
    let texts: Vec<_> = texts.iter().map(|b| b.text.as_str()).collect();
    assert_eq!(texts, ["Hello you", "waiting: more", "turn ended"]);
}

/// What the chat itself says during a turn is only in this Ruvi, so it must
/// not split the agent's text: another Ruvi would split it elsewhere.
#[tokio::test]
async fn a_message_that_waits_does_not_split_the_agents_text() {
    let mut ruvi = Ruvi::new();
    let feed = Feed::new(ruvi.host.clone(), 1, News::default());
    let turn = feed.of_turn(KEY);
    stream(&turn, "Hel");
    feed.put(ChatBlockKind::Notice, "waiting: more");
    stream(&turn, "lo");
    turn.put(ChatBlockKind::Tool, "Read a.rs");
    stream(&turn, "Done.");
    let shown = calls(&mut ruvi, &feed).await;
    let expected = [
        "append: Hel",
        "append: waiting: more",
        "write: lo",
        "append: Read a.rs",
        "append: Done.",
    ];
    assert_eq!(shown, expected);
}

/// The next turn is not in the text of one that never ended.
#[tokio::test]
async fn each_turn_has_its_own_text() {
    let mut ruvi = Ruvi::new();
    let feed = Feed::new(ruvi.host.clone(), 1, News::default());
    stream(&feed.of_turn(KEY), "one");
    stream(&feed.of_turn("00000000000000ab"), "two");
    stream(&feed, "three");
    let shown = calls(&mut ruvi, &feed).await;
    assert_eq!(shown, ["append: one", "append: two", "append: three"]);
}

/// The chat dropped the first blocks of a turn that was too long for it, so
/// they don't come back at its end.
#[tokio::test]
async fn what_a_full_chat_dropped_stays_dropped() {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    crate::test_daemon::fake(dir.path(), &[("chat/save", json!({}))]);
    let target = Target {
        id: ID.to_owned(),
        project_root: "/p".into(),
        socket: dir.path().join("daemon.sock").into(),
    };
    let block = |block: u64| Block {
        writer: KEY.to_owned(),
        block,
        kind: "tool".to_owned(),
        text: format!("tool {block}"),
        names: None,
        at: None,
    };
    let kept = usize::try_from(KEPT_BLOCKS).unwrap();
    let history: Vec<Block> = (3..).take(kept).map(block).collect();
    let feed = Feed::new(ruvi.host.clone(), 1, News::default()).saved(
        Saver::new(ruvi.host.clone()),
        target,
        history,
    );
    calls(&mut ruvi, &feed).await;
    let turn = feed.of_turn(KEY);
    let last = KEPT_BLOCKS + 2;
    for number in 1..=last + 1 {
        turn.put(ChatBlockKind::Tool, &format!("tool {number}"));
    }
    let shown = calls(&mut ruvi, &feed).await;
    assert_eq!(shown, [format!("append: tool {}", last + 1)]);
}

/// The daemon forgets the turn only once all of it is in the saved chat.
#[tokio::test]
async fn a_turn_that_could_not_be_saved_is_not_confirmed() {
    let (dir, ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    let target = |socket: &str| Target {
        id: ID.to_owned(),
        project_root: "/p".into(),
        socket: dir.path().join(socket).join("daemon.sock").into(),
    };
    std::fs::create_dir(dir.path().join("full")).unwrap();
    std::fs::create_dir(dir.path().join("fine")).unwrap();
    let calls = [("chat/save", json!({})), ("turn/saved", json!({}))];
    let full = fake_calls(&dir.path().join("full"), &calls[1..]);
    let fine = fake_calls(&dir.path().join("fine"), &calls);
    let saver = Saver::new(ruvi.host.clone());
    for dir in ["full", "fine"] {
        let feed = Feed::new(ruvi.host.clone(), 1, News::default());
        let feed = feed.saved(saver.clone(), target(dir), Vec::new());
        let turn = feed.of_turn(KEY);
        stream(&turn, "Hi");
        turn.confirm();
    }
    saver.finish().await;
    let methods = |calls: &std::sync::Mutex<Vec<Value>>| -> Vec<Value> {
        let calls = calls.lock().unwrap();
        calls.iter().map(|call| call["method"].clone()).collect()
    };
    assert!(!methods(&full).contains(&json!("turn/saved")));
    assert_eq!(methods(&fine).last().unwrap(), "turn/saved");
    let last = fine.lock().unwrap().last().unwrap()["params"].clone();
    assert_eq!(last, json!({ "repoPath": "/p", "id": ID, "key": KEY }));
}
