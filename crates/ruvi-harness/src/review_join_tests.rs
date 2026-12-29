//! Plugin `review/join` tests: two agents and an unsaved edit in an open
//! buffer all survive, dual-edited symbols are marked in both the review
//! description and walkthrough, and holds/RPC errors fail closed.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::thread::JoinHandle;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc;

use super::*;

const BASE_LIB: &str = "fn alpha() { 1 }\nfn beta() { 2 }\nfn gamma() { 3 }\n";
const AGENT_A_LIB: &str = "fn alpha() { 10 }\nfn beta() { 2 }\nfn gamma() { 3 }\n";
const AGENT_B_LIB: &str = "fn alpha() { 1 }\nfn beta() { 2 }\nfn gamma() { 30 }\n";
const USER_UNSAVED_LIB: &str = "fn alpha() { 1 }\nfn beta() { 20 }\nfn gamma() { 3 }\n";
const JOINED_A: &str = "fn alpha() { 10 }\nfn beta() { 20 }\nfn gamma() { 3 }\n";
const JOINED_AB: &str = "fn alpha() { 10 }\nfn beta() { 20 }\nfn gamma() { 30 }\n";

/// `daemon/status`, `review/prepare`, `review/join` and `chat/reviewed`.
const CALLS_PER_TURN: usize = 4;

/// How long a test waits for the plugin's next request.
const ANSWER_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

struct JoinDaemonTurn {
    prepared: Value,
    join_reply: Result<Value, String>,
}

fn join_daemon(dir: &Path, turns: Vec<JoinDaemonTurn>) -> JoinHandle<Vec<Value>> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        let mut seen_joins = Vec::new();
        for turn in turns {
            for _ in 0..CALLS_PER_TURN {
                let stream = listener.accept().unwrap();
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 0 {
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let reply = match request["method"].as_str().unwrap() {
                        "daemon/status" => {
                            json!({ "jsonrpc": "2.0", "id": request["id"], "result": { "writePolicy": REVIEW_POLICY } })
                        }
                        "review/prepare" => {
                            json!({ "jsonrpc": "2.0", "id": request["id"], "result": turn.prepared })
                        }
                        "review/join" => {
                            seen_joins.push(request["params"].clone());
                            match &turn.join_reply {
                                Ok(result) => {
                                    json!({ "jsonrpc": "2.0", "id": request["id"], "result": result })
                                }
                                Err(msg) => {
                                    json!({ "jsonrpc": "2.0", "id": request["id"], "error": { "code": -32000, "message": msg } })
                                }
                            }
                        }
                        "chat/reviewed" => {
                            json!({ "jsonrpc": "2.0", "id": request["id"], "result": {} })
                        }
                        other => panic!("unexpected call {other}"),
                    };
                    writeln!(writer, "{reply}").unwrap();
                    line.clear();
                }
            }
        }
        seen_joins
    })
}

async fn expect_req(rx: &mut mpsc::UnboundedReceiver<Value>, method: &str) -> Value {
    let message = rx.recv().await.unwrap();
    assert_eq!(message["method"], method, "{message}");
    message
}

fn reply(host: &Host, request: &Value, result: &Value) {
    host.complete(&json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }));
}

fn prepared_single(path: &str, base_text: &str, agent_text: &str, head_char: &str) -> Value {
    json!({
        "base": "b".repeat(40),
        "head": head_char.repeat(40),
        "plan": {
            "changes": [
                { "path": path, "base": "x", "baseSha256": text_sha256(base_text), "text": agent_text },
            ],
            "leftOut": [],
            "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
        },
        "walkthrough": null,
    })
}

#[tokio::test]
async fn two_agents_and_unsaved_edit_in_open_buffer_all_survive() {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let file_path = root.path().join("src/lib.rs");
    std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
    std::fs::write(&file_path, BASE_LIB).unwrap();

    let turns = vec![
        JoinDaemonTurn {
            prepared: prepared_single("src/lib.rs", BASE_LIB, AGENT_A_LIB, "a"),
            join_reply: Ok(json!({
                "results": [{ "path": "src/lib.rs", "outcome": "joined", "text": JOINED_A, "bothSides": [] }]
            })),
        },
        JoinDaemonTurn {
            prepared: prepared_single("src/lib.rs", BASE_LIB, AGENT_B_LIB, "c"),
            join_reply: Ok(json!({
                "results": [{ "path": "src/lib.rs", "outcome": "joined", "text": JOINED_AB, "bothSides": [] }]
            })),
        },
    ];
    let served = join_daemon(sock.path(), turns);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, reviews) = (Host::new(tx), Reviews::default());
    let target_a = Target {
        id: "a-1".to_owned(),
        project_root: root.path().to_path_buf(),
        socket: sock.path().join(DEFAULT_SOCKET_NAME).into(),
    };
    let target_b = Target {
        id: "b-1".to_owned(),
        project_root: root.path().to_path_buf(),
        socket: sock.path().join(DEFAULT_SOCKET_NAME).into(),
    };

    // Turn A: open buffer holds user's unsaved edit (version 1); disk still has BASE_LIB.
    let run_a = tokio::spawn({
        let (host, reviews, target) = (host.clone(), reviews.clone(), target_a.clone());
        async move { after_turn(&host, &target, &reviews, |_, _| (), false).await }
    });
    let state = expect_req(&mut rx, methods::EDITOR_STATE).await;
    reply(
        &host,
        &state,
        &json!({ "buffers": [{ "buffer": 4, "path": file_path }] }),
    );
    let text_req = expect_req(&mut rx, methods::EDITOR_TEXT).await;
    reply(
        &host,
        &text_req,
        &json!({ "text": USER_UNSAVED_LIB, "version": 1 }),
    );
    let propose_a = expect_req(&mut rx, methods::REVIEW_PROPOSE).await;
    assert_eq!(propose_a["params"]["changes"][0]["buffer"], 4);
    assert_eq!(propose_a["params"]["changes"][0]["version"], 1);
    assert_eq!(
        propose_a["params"]["changes"][0]["edits"][0]["text"],
        JOINED_A
    );
    reply(&host, &propose_a, &json!({ "review": 1 }));
    assert_eq!(run_a.await.unwrap(), Ok(None));

    // Turn B: buffer now holds JOINED_A (version 2); disk still has BASE_LIB.
    let run_b = tokio::spawn({
        let (host, reviews, target) = (host.clone(), reviews.clone(), target_b.clone());
        async move { after_turn(&host, &target, &reviews, |_, _| (), false).await }
    });
    let state = expect_req(&mut rx, methods::EDITOR_STATE).await;
    reply(
        &host,
        &state,
        &json!({ "buffers": [{ "buffer": 4, "path": file_path }] }),
    );
    let text_req = expect_req(&mut rx, methods::EDITOR_TEXT).await;
    reply(&host, &text_req, &json!({ "text": JOINED_A, "version": 2 }));
    let propose_b = expect_req(&mut rx, methods::REVIEW_PROPOSE).await;
    assert_eq!(propose_b["params"]["changes"][0]["buffer"], 4);
    assert_eq!(propose_b["params"]["changes"][0]["version"], 2);
    assert_eq!(
        propose_b["params"]["changes"][0]["edits"][0]["text"],
        JOINED_AB
    );
    reply(&host, &propose_b, &json!({ "review": 2 }));
    assert_eq!(run_b.await.unwrap(), Ok(None));

    let seen_joins = served.join().unwrap();
    assert_eq!(seen_joins.len(), 2);
    assert_eq!(seen_joins[0]["files"][0]["current"], USER_UNSAVED_LIB);
    assert_eq!(seen_joins[1]["files"][0]["current"], JOINED_A);
    assert_eq!(std::fs::read_to_string(&file_path).unwrap(), BASE_LIB);
}

#[tokio::test]
async fn dual_edited_symbol_is_marked_in_summary_and_walkthrough() {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(root.path().join("lib.rs"), USER_UNSAVED_LIB).unwrap();
    let prepared = json!({
        "base": "b".repeat(40),
        "head": "h".repeat(40),
        "plan": {
            "changes": [
                { "path": "lib.rs", "base": "x", "baseSha256": text_sha256(BASE_LIB), "text": AGENT_A_LIB },
            ],
            "leftOut": [],
            "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
        },
        "walkthrough": {
            "title": "Walkthrough",
            "nodes": [
                { "id": "summary", "title": "Walkthrough", "target": { "kind": "none" } },
                { "id": "sym:lib.rs:shared:fn", "title": "shared", "body": "Changed.", "kind": "explain", "tags": ["changed"], "target": { "kind": "review", "file": "lib.rs" } },
                { "id": "sym:lib.rs:other:fn", "title": "other", "body": "Changed.", "kind": "explain", "tags": ["changed"], "target": { "kind": "review", "file": "lib.rs" } },
            ],
        },
    });
    let join_reply = Ok(json!({
        "results": [{
            "path": "lib.rs",
            "outcome": "joined",
            "text": JOINED_A,
            "bothSides": [{ "qualname": "shared", "kind": "fn" }],
        }]
    }));
    let served = join_daemon(
        sock.path(),
        vec![JoinDaemonTurn {
            prepared,
            join_reply,
        }],
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, reviews) = (Host::new(tx), Reviews::default());
    let target = Target {
        id: "a-1".to_owned(),
        project_root: root.path().to_path_buf(),
        socket: sock.path().join(DEFAULT_SOCKET_NAME).into(),
    };
    let run = tokio::spawn({
        let (host, reviews, target) = (host.clone(), reviews.clone(), target.clone());
        async move { after_turn(&host, &target, &reviews, |_, _| (), false).await }
    });
    let state = expect_req(&mut rx, methods::EDITOR_STATE).await;
    reply(&host, &state, &json!({ "buffers": [] }));
    let propose = expect_req(&mut rx, methods::REVIEW_PROPOSE).await;
    let desc = propose["params"]["description"].as_str().unwrap();
    assert!(desc.contains("Edited on both sides"), "{desc}");
    assert!(desc.contains("lib.rs: fn shared"), "{desc}");
    reply(&host, &propose, &json!({ "review": 7 }));

    let flow = expect_req(&mut rx, methods::UI_FLOW_OPEN).await;
    let nodes = &flow["params"]["nodes"];
    assert_eq!(nodes[1]["kind"], "risk");
    assert_eq!(nodes[1]["tags"], json!(["changed", "risk"]));
    assert!(
        nodes[1]["body"]
            .as_str()
            .unwrap()
            .contains("Both sides changed this symbol.")
    );
    assert_eq!(nodes[2]["kind"], "explain");
    assert_eq!(nodes[2]["tags"], json!(["changed"]));
    reply(&host, &flow, &json!({ "flow": 3 }));

    assert_eq!(run.await.unwrap(), Ok(None));
    assert_eq!(served.join().unwrap().len(), 1);
}

#[tokio::test]
async fn held_join_and_rpc_error_fail_closed() {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(root.path().join("conflict.rs"), USER_UNSAVED_LIB).unwrap();
    std::fs::write(root.path().join("clean.rs"), BASE_LIB).unwrap();
    let prepared = json!({
        "base": "b".repeat(40),
        "head": "h".repeat(40),
        "plan": {
            "changes": [
                { "path": "conflict.rs", "base": "x", "baseSha256": text_sha256(BASE_LIB), "text": AGENT_A_LIB },
                { "path": "clean.rs", "base": "y", "baseSha256": text_sha256(BASE_LIB), "text": AGENT_A_LIB },
            ],
            "leftOut": [],
            "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
        },
        "walkthrough": {
            "title": "Walkthrough",
            "nodes": [
                { "id": "c", "title": "conflict", "body": "Changed.", "target": { "kind": "review", "file": "conflict.rs" } },
                { "id": "ok", "title": "clean", "body": "Changed.", "target": { "kind": "review", "file": "clean.rs" } },
            ],
        },
    });
    let served = join_daemon(
        sock.path(),
        vec![JoinDaemonTurn {
            prepared,
            join_reply: Err("join sandbox down".to_owned()),
        }],
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, reviews) = (Host::new(tx), Reviews::default());
    let target = Target {
        id: "a-1".to_owned(),
        project_root: root.path().to_path_buf(),
        socket: sock.path().join(DEFAULT_SOCKET_NAME).into(),
    };
    let run = tokio::spawn({
        let (host, reviews, target) = (host.clone(), reviews.clone(), target.clone());
        async move { after_turn(&host, &target, &reviews, |_, _| (), false).await }
    });
    let state = expect_req(&mut rx, methods::EDITOR_STATE).await;
    reply(&host, &state, &json!({ "buffers": [] }));
    let propose = expect_req(&mut rx, methods::REVIEW_PROPOSE).await;
    assert_eq!(propose["params"]["changes"].as_array().unwrap().len(), 1);
    let desc = propose["params"]["description"].as_str().unwrap();
    assert!(
        desc.contains("conflict.rs: changed on both sides"),
        "{desc}"
    );
    assert!(desc.contains("join sandbox down"), "{desc}");
    reply(&host, &propose, &json!({ "review": 9 }));
    let flow = expect_req(&mut rx, methods::UI_FLOW_OPEN).await;
    assert_eq!(
        flow["params"]["nodes"][0]["target"],
        json!({ "kind": "none" })
    );
    assert_eq!(flow["params"]["nodes"][1]["target"]["review"], 9);
    reply(&host, &flow, &json!({ "flow": 4 }));
    assert_eq!(run.await.unwrap(), Ok(None));
    assert_eq!(served.join().unwrap().len(), 1);
}

#[tokio::test]
async fn an_unsaved_edit_is_found_when_ruvi_opened_the_file_by_a_relative_path() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("lib.rs"), BASE_LIB).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let read = tokio::spawn({
        let (host, root) = (host.clone(), root.path().to_path_buf());
        async move {
            let buffers = open_buffers(&host).await.unwrap();
            current(&host, &root, &buffers, "lib.rs").await
        }
    });
    let state = expect_req(&mut rx, methods::EDITOR_STATE).await;
    let open = json!({ "cwd": root.path(), "buffers": [{ "buffer": 4, "path": "lib.rs" }] });
    reply(&host, &state, &open);
    let text = tokio::time::timeout(ANSWER_LIMIT, expect_req(&mut rx, methods::EDITOR_TEXT))
        .await
        .expect("the open buffer is read, not the disk");
    let unsaved = json!({ "text": USER_UNSAVED_LIB, "version": 2 });
    reply(&host, &text, &unsaved);
    let Current::Text { text, buffer } = read.await.unwrap() else {
        panic!("no text");
    };
    assert_eq!((text.as_str(), buffer), (USER_UNSAVED_LIB, Some((4, 2))));
}

/// Only a plain file of a size that a review can carry is read.
#[tokio::test]
async fn what_is_no_plain_file_or_too_large_is_unreadable() {
    let root = tempfile::tempdir().unwrap();
    let pipe = root.path().join("pipe.rs");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let large = std::fs::File::create(root.path().join("large.rs")).unwrap();
    large.set_len(MAX_REVIEW_BYTES as u64 + 1).unwrap();
    for path in ["pipe.rs", "large.rs"] {
        let root = root.path().to_path_buf();
        // On a thread of its own, so that one that waits fails the test.
        let (tx, mut rx) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let host = Host::new(mpsc::unbounded_channel().0);
            let runtime = tokio::runtime::Builder::new_current_thread().build();
            let read = runtime.unwrap().block_on(current(&host, &root, &[], path));
            tx.send(read)
        });
        let read = tokio::time::timeout(ANSWER_LIMIT, rx.recv()).await;
        let read = read.expect("the read waits").unwrap();
        assert!(matches!(read, Current::Unreadable), "{path}");
    }
}
