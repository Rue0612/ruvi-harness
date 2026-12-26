use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::thread::JoinHandle;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;

/// A daemon that answers one `review/proofs` with `answer` (or an error
/// when it is `null`) and returns the params it saw.
fn daemon(dir: &Path, answer: Value) -> JoinHandle<Value> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept_verified().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], REVIEW_PROOFS);
        let reply = if answer.is_null() {
            json!({ "jsonrpc": "2.0", "id": request["id"], "error": { "code": -1, "message": "no bwrap" } })
        } else {
            json!({ "jsonrpc": "2.0", "id": request["id"], "result": answer })
        };
        writeln!(writer, "{reply}").unwrap();
        request["params"].clone()
    })
}

fn opened(dir: &Path) -> OpenedReview {
    let mut files = Review::default();
    files.proposed_paths.insert("src/a_tests.rs".to_owned());
    OpenedReview {
        target: Target {
            id: "a-1".to_owned(),
            project_root: dir.to_path_buf(),
            socket: dir.join(DEFAULT_SOCKET_NAME),
        },
        base: "b".repeat(40),
        head: "h".repeat(40),
        flow: json!(3),
        review: json!(5),
        files,
        accepted: Accepted::default(),
    }
}

/// The daemon's proof nodes go into the open walkthrough as upserts, with
/// their review targets pointed at the opened review, and its errors become
/// one node, so a proof that could not run is never silent.
#[tokio::test]
async fn proof_nodes_are_added_to_the_open_walkthrough() {
    let dir = tempfile::tempdir().unwrap();
    let answer = json!({
        "nodes": [{
            "id": "proof:src/a_tests.rs:adds", "title": "adds · Red→Green",
            "body": "Fails before.", "kind": "tip",
            "target": { "kind": "review", "file": "src/a_tests.rs" }, "tags": ["proofs"],
        }],
        "groups": [{ "label": "Tests", "countLabel": "Red→Green" }],
        "errors": ["cargo could not start: no lease"],
    });
    let served = daemon(dir.path(), answer);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let run = tokio::spawn(add_proofs(host.clone(), opened(dir.path())));
    let update = rx.recv().await.unwrap();
    assert_eq!(update["method"], methods::UI_FLOW_UPDATE);
    assert_eq!(update["params"]["flow"], 3);
    assert_eq!(update["params"]["groups"][0]["countLabel"], "Red→Green");
    let nodes = &update["params"]["upsertNodes"];
    assert_eq!(nodes[0]["target"]["review"], 5);
    assert_eq!(nodes[1]["id"], PROOF_PROBLEMS_NODE_ID);
    assert!(nodes[1]["body"].as_str().unwrap().contains("no lease"));
    host.complete(&json!({ "jsonrpc": "2.0", "id": update["id"], "result": {} }));
    run.await.unwrap();
    let params = served.join().unwrap();
    assert_eq!(params["id"], "a-1");
    assert_eq!(params["base"], "b".repeat(40));
    assert_eq!(params["head"], "h".repeat(40));
    assert_eq!(params["open"], json!([]));
}

/// When the daemon refuses, the walkthrough still says why proofs are
/// missing.
#[tokio::test]
async fn a_refused_run_shows_why() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(dir.path(), Value::Null);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let run = tokio::spawn(add_proofs(host.clone(), opened(dir.path())));
    let update = rx.recv().await.unwrap();
    let nodes = update["params"]["upsertNodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["id"], PROOF_PROBLEMS_NODE_ID);
    assert!(update["params"].get("groups").is_none());
    assert!(nodes[0]["body"].as_str().unwrap().contains("no bwrap"));
    host.complete(&json!({ "jsonrpc": "2.0", "id": update["id"], "result": {} }));
    run.await.unwrap();
    served.join().unwrap();
}
