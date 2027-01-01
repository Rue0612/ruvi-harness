//! What a chat showed, saved in a real daemon and read back.

use crate::news::News;

use super::*;
use crate::chat_feed::{Feed, Opens};
use crate::chat_output::ChatOut;
use crate::test_daemon::{Daemon, Ruvi};
use ruvi_plugin_sdk::protocol::ChatBlockKind;

const ID: &str = "claude-1";

/// A tab with `target`'s chat as it was saved.
async fn open(ruvi: &Ruvi, saver: &Saver, target: &Target, tab: u64) -> Feed {
    let history = saver.read(target).await.unwrap();
    Feed::new(ruvi.host.clone(), tab, News::default()).saved(saver.clone(), target.clone(), history)
}

fn stream(feed: &Feed, text: &str) {
    feed.show(ChatOut::Stream(text.to_owned()));
}

/// Every kind of block comes back in order, with streamed text whole and a
/// block that changed as it was last.
#[tokio::test]
async fn a_chat_opened_again_shows_what_it_did() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    let target = daemon.chat(ID, "Fix it", 0);
    let saver = Saver::new(ruvi.host.clone());
    let first = open(&ruvi, &saver, &target, 1).await;
    first.show(crate::chat_output::user_text("Fix it"));
    stream(&first, "On ");
    stream(&first, "it.");
    first.show(ChatOut::Tool {
        text: "Edit src/lib.rs".to_owned(),
        names: "src/lib.rs".to_owned(),
    });
    let ask = first.wait(ChatBlockKind::Permission, "Run?", None);
    first.update(ask, "Run?\nallowed once");
    stream(&first, "Done, but");
    first.flush();
    for method in ["append", "append", "write", "append", "append", "pending"] {
        ruvi.take(&format!("chat/{method}"), &Value::Null).await;
    }
    ruvi.take(methods::CHAT_UPDATE, &Value::Null).await;
    ruvi.take(methods::CHAT_APPEND, &Value::Null).await;

    let again = open(&ruvi, &saver, &target, 2).await;
    let shown = ruvi.take(methods::CHAT_APPEND, &Value::Null).await;
    assert_eq!(
        shown["blocks"],
        json!([
            { "id": 1, "kind": "user", "text": "Fix it" },
            { "id": 2, "kind": "agent", "text": "On it." },
            { "id": 3, "kind": "tool", "text": "Edit src/lib.rs" },
            { "id": 4, "kind": "permission", "text": "Run?\nallowed once" },
            { "id": 5, "kind": "agent", "text": "Done, but" },
        ])
    );
    assert_eq!(again.opens(3), Some(Opens::File("src/lib.rs".to_owned())));

    // What comes next goes after it, also in the next tab.
    again.show(crate::chat_output::user_text("And now?"));
    ruvi.take(methods::CHAT_APPEND, &Value::Null).await;
    let texts = |blocks: Vec<Block>| blocks.into_iter().map(|b| b.text).collect::<Vec<_>>();
    let all = texts(saver.read(&target).await.unwrap());
    assert_eq!(all.len(), 6);
    assert_eq!(all[5], "And now?");
}

/// A message about a goal still says so, by the goal's name.
#[tokio::test]
async fn a_saved_message_keeps_the_goal_it_was_about() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    let target = daemon.chat(ID, "Fix it", 0);
    let saver = Saver::new(ruvi.host.clone());
    let first = open(&ruvi, &saver, &target, 1).await;
    first.show(ChatOut::About {
        goal: "Save faster".to_owned(),
        text: "What is missing?".to_owned(),
    });
    let shown = ruvi.take(methods::CHAT_APPEND, &Value::Null).await;
    let user = json!([{ "id": 1, "kind": "user", "text": "What is missing?",
        "subject": { "label": "GOAL", "text": "Save faster" } }]);
    assert_eq!(shown["blocks"], user);

    open(&ruvi, &saver, &target, 2).await;
    let again = ruvi.take(methods::CHAT_APPEND, &Value::Null).await;
    assert_eq!(again["blocks"], user);
}

/// A long chat arrives whole, in calls that Ruvi and the daemon take.
#[tokio::test]
async fn a_long_chat_comes_back_whole() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    let target = daemon.chat(ID, "Fix it", 0);
    let saver = Saver::new(ruvi.host.clone());
    let long = "é\n".repeat(16 * 1024);
    let first = open(&ruvi, &saver, &target, 1).await;
    for _ in 0..50 {
        first.show(crate::chat_output::user_text(&long));
        ruvi.take(methods::CHAT_APPEND, &Value::Null).await;
    }
    open(&ruvi, &saver, &target, 2).await;
    let mut blocks = 0;
    while blocks < 50 {
        let shown = ruvi.take(methods::CHAT_APPEND, &Value::Null).await;
        let shown = shown["blocks"].as_array().unwrap();
        assert!(shown.len() <= TOGETHER && shown.iter().all(|b| b["text"] == *long));
        blocks += shown.len();
    }
}

/// A chat that was deleted stays deleted, without a word: the user did it.
#[tokio::test]
async fn a_deleted_chat_takes_no_more() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    let target = daemon.chat(ID, "Fix it", 0);
    let saver = Saver::new(ruvi.host.clone());
    let feed = open(&ruvi, &saver, &target, 1).await;
    call(&target, "chat/delete", json!({})).unwrap();
    feed.show(crate::chat_output::user_text("Still there?"));
    ruvi.take(methods::CHAT_APPEND, &Value::Null).await;
    saver.finish().await;
    assert!(ruvi.is_quiet());
    assert!(saver.read(&target).await.is_err());
}

/// The first problem is told, and only the first.
#[tokio::test]
async fn a_chat_that_cannot_be_saved_says_so_once() {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    crate::test_daemon::fake(dir.path(), &[]);
    let target = Target {
        id: ID.to_owned(),
        project_root: "/p".into(),
        socket: dir.path().join("daemon.sock").into(),
    };
    let saver = Saver::new(ruvi.host.clone());
    let feed = Feed::new(ruvi.host.clone(), 1, News::default());
    let feed = feed.saved(saver.clone(), target, Vec::new());
    for _ in 0..3 {
        feed.show(crate::chat_output::user_text("Hi"));
        saver.finish().await;
    }
    let mut told = Vec::new();
    for _ in 0..4 {
        let (method, params) = ruvi.next(&Value::Null).await;
        if method == methods::UI_NOTIFY {
            told.push(params["message"].clone());
        }
    }
    assert_eq!(told, ["chats are not saved: no chat/save here"]);
    assert!(ruvi.is_quiet());
}

/// When a concurrent write or compaction invalidates a mid-pagination cursor,
/// `read` discards the partial pages and restarts cleanly from offset zero.
#[test]
fn concurrent_compaction_reset_restarts_read_cleanly() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&socket).unwrap();

    let server = std::thread::spawn(move || {
        let mut step = 0usize;
        while step < 4 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            let params = &req["params"];
            let result = match step {
                0 => {
                    assert_eq!(params["from"], json!(0));
                    json!({
                        "blocks": [{ "writer": "a", "block": 1, "kind": "user", "text": "old-1" }],
                        "next": 128,
                        "revision": 11
                    })
                }
                1 => {
                    assert_eq!(params["from"], json!(128));
                    assert_eq!(params["revision"], json!(11));
                    json!({ "blocks": [], "next": null, "reset": true })
                }
                2 => {
                    assert_eq!(params["from"], json!(0));
                    assert_eq!(params.get("revision"), None);
                    json!({
                        "blocks": [{ "writer": "a", "block": 1, "kind": "user", "text": "new-1" }],
                        "next": 128,
                        "revision": 22
                    })
                }
                _ => {
                    assert_eq!(params["from"], json!(128));
                    assert_eq!(params["revision"], json!(22));
                    json!({
                        "blocks": [{ "writer": "a", "block": 2, "kind": "agent", "text": "new-2" }],
                        "next": null
                    })
                }
            };
            let reply = json!({ "jsonrpc": "2.0", "id": req["id"], "result": result });
            writeln!(stream, "{reply}").unwrap();
            step += 1;
        }
    });

    let target = Target {
        id: ID.to_owned(),
        project_root: "/p".into(),
        socket: socket.into(),
    };
    let blocks = read(&target).unwrap();
    server.join().unwrap();
    let texts: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
    assert_eq!(texts, ["new-1", "new-2"]);
}

#[test]
fn a_block_that_changed_between_two_pages_shows_once() {
    let block = |number: u64, text: &str| Block {
        writer: "a".to_owned(),
        block: number,
        kind: "agent".to_owned(),
        text: text.to_owned(),
        names: None,
        at: None,
    };
    let pages = vec![block(1, "wor"), block(2, "next"), block(1, "work done")];
    assert_eq!(latest(pages), [block(1, "work done"), block(2, "next")]);
}
