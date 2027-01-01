use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::thread::JoinHandle;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_plugin_sdk::protocol::methods;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::chat::Target;
use crate::review_wire::Plan;

/// A daemon that answers one `review/proofs` with `answer` (or an error
/// when it is `null`) and returns the params it saw.
fn daemon(dir: &Path, answer: Value) -> JoinHandle<Value> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        let stream = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], REVIEW_PROOFS);
        let reply = if answer.is_null() {
            json!({ "jsonrpc": "2.0", "id": request["id"], "error": { "code": -1, "message": "no sandbox" } })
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
        work: Arc::new(Work {
            target: Target {
                id: "a-1".to_owned(),
                project_root: dir.to_path_buf(),
                socket: dir.join(DEFAULT_SOCKET_NAME).into(),
            },
            base: "b".repeat(40),
            head: "h".repeat(40),
            plan: Plan::default(),
            title: None,
            of_team: false,
        }),
        review: 5,
        files,
        raw_nodes: Vec::new(),
        nodes: Vec::new(),
        accepted: Accepted::default(),
        outcomes: Outcomes::default(),
        checks: Checks::default(),
        pull: crate::review_pull_text::Pull::default(),
    }
}

/// The daemon's proof nodes point at the opened review, and its errors become
/// one node, so a proof that could not run is never silent.
#[tokio::test]
async fn proof_nodes_point_at_the_review() {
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
    let (tx, _rx) = mpsc::unbounded_channel();
    let (nodes, groups) = prove(&Host::new(tx), &opened(dir.path()), "r-1").await;
    assert_eq!(groups[0]["countLabel"], "Red→Green");
    assert_eq!(nodes[0]["target"]["review"], 5);
    assert_eq!(nodes[1]["id"], PROOF_PROBLEMS_NODE_ID);
    assert_eq!(nodes[1]["kind"], "risk");
    assert_eq!(nodes[1]["actions"][0]["id"], PROOF_RETRY_ACTION_ID);
    assert!(nodes[1]["body"].as_str().unwrap().contains("no lease"));
    let params = served.join().unwrap();
    assert_eq!(params["id"], "a-1");
    assert_eq!(params["run"], "r-1");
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
    let (tx, _rx) = mpsc::unbounded_channel();
    let (nodes, groups) = prove(&Host::new(tx), &opened(dir.path()), "r-1").await;
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["id"], PROOF_PROBLEMS_NODE_ID);
    assert_eq!(nodes[0]["kind"], "risk");
    assert_eq!(groups, Vec::<Value>::new());
    assert!(nodes[0]["body"].as_str().unwrap().contains("no sandbox"));
    served.join().unwrap();
}

/// The reasons keep their lines, and nothing in them is hidden from the user.
#[test]
fn the_reasons_show_hidden_characters() {
    let node = problems_node(&[
        "cargo test a\u{202e}b: not allowed".to_owned(),
        "no lease\u{1b}[2J".to_owned(),
    ]);
    assert_eq!(
        node["body"],
        "cargo test a\\u202eb: not allowed\nno lease\\u001b[2J"
    );
}

/// The red run and the green one can fail for the same reason.
#[test]
fn a_reason_is_told_once() {
    let [cargo, lease] = ["no cargo", "no lease"].map(str::to_owned);
    let node = problems_node(&[cargo.clone(), lease, cargo]);
    assert_eq!(node["body"], "no cargo\nno lease");
}

/// `Retry` on the map runs the proofs again without opening the review again.
#[tokio::test]
async fn retry_runs_the_proofs_again() {
    let dir = tempfile::tempdir().unwrap();
    let listener = DaemonSocket::bind(dir.path().join(DEFAULT_SOCKET_NAME)).unwrap();
    let served = std::thread::spawn(move || {
        for attempt in 0..2 {
            let stream = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut line = String::new();
            BufReader::new(stream).read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["method"], REVIEW_PROOFS);
            let result = if attempt == 0 {
                json!({
                    "nodes": [],
                    "groups": [],
                    "errors": ["error: first line\nsecond line detail"],
                })
            } else {
                json!({
                    "nodes": [{ "id": "gates", "title": "Checks", "target": { "kind": "none" } }],
                    "groups": [],
                    "errors": [],
                })
            };
            let reply = json!({ "jsonrpc": "2.0", "id": req["id"], "result": result });
            writeln!(writer, "{reply}").unwrap();
        }
    });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let tests = crate::review_again::Tests::default();
    tests.opened(opened(dir.path()));
    tests.mapped(&host, 5, &json!(42), (Vec::new(), Vec::new()));

    // First run fails and upserts `proof-problems`.
    let first = flow_update(&mut rx).await;
    assert_eq!(first["method"], methods::UI_FLOW_UPDATE);
    assert_eq!(
        first["params"]["upsertNodes"][0]["id"],
        PROOF_PROBLEMS_NODE_ID
    );
    let on_map = &first["params"]["actions"][0];
    assert_eq!(on_map["id"], PROOF_RETRY_ACTION_ID);
    host.complete(&json!({ "jsonrpc": "2.0", "id": first["id"], "result": null }));

    // Trigger Retry -> re-runs proofs and removes `proof-problems` on success.
    tests.action(
        &host,
        &json!({ "flow": 42, "action": PROOF_RETRY_ACTION_ID }),
    );
    let again = flow_update(&mut rx).await;
    assert_eq!(again["method"], methods::UI_FLOW_UPDATE);
    host.complete(&json!({ "jsonrpc": "2.0", "id": again["id"], "result": null }));
    let passed = flow_update(&mut rx).await;
    assert_eq!(passed["method"], methods::UI_FLOW_UPDATE);
    assert_eq!(
        passed["params"]["removeNodes"],
        json!([PROOF_PROBLEMS_NODE_ID])
    );
    assert_eq!(passed["params"]["actions"], json!([]));
    host.complete(&json!({ "jsonrpc": "2.0", "id": passed["id"], "result": null }));
    served.join().unwrap();
}

/// The next update of a map. What Ruvi hears of the pull request is not one.
async fn flow_update(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    loop {
        let sent = rx.recv().await.unwrap();
        if sent["method"] == methods::UI_FLOW_UPDATE {
            return sent;
        }
    }
}
