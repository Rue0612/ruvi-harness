use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::thread::JoinHandle;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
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
        work: Arc::new(Work {
            target: Target {
                id: "a-1".to_owned(),
                project_root: dir.to_path_buf(),
                socket: dir.join(DEFAULT_SOCKET_NAME),
            },
            base: "b".repeat(40),
            head: "h".repeat(40),
            plan: Plan::default(),
        }),
        review: 5,
        files,
        raw_nodes: Vec::new(),
        nodes: Vec::new(),
        accepted: Accepted::default(),
        outcomes: Outcomes::default(),
        mutations: Mutations::default(),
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
    let ProofResult {
        nodes,
        groups,
        errors,
    } = prove(&Host::new(tx), &opened(dir.path())).await;
    assert_eq!(groups[0]["countLabel"], "Red→Green");
    assert_eq!(nodes[0]["target"]["review"], 5);
    assert_eq!(nodes[1]["id"], PROOF_PROBLEMS_NODE_ID);
    assert_eq!(nodes[1]["kind"], "risk");
    assert_eq!(nodes[1]["actions"][0]["id"], PROOF_LOG_ACTION_ID);
    assert_eq!(nodes[1]["actions"][1]["id"], PROOF_RETRY_ACTION_ID);
    assert!(nodes[1]["body"].as_str().unwrap().contains("no lease"));
    assert_eq!(errors, vec!["cargo could not start: no lease"]);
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
    let (tx, _rx) = mpsc::unbounded_channel();
    let ProofResult {
        nodes,
        groups,
        errors,
    } = prove(&Host::new(tx), &opened(dir.path())).await;
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["id"], PROOF_PROBLEMS_NODE_ID);
    assert_eq!(nodes[0]["kind"], "risk");
    assert_eq!(groups, Vec::<Value>::new());
    assert!(nodes[0]["body"].as_str().unwrap().contains("no bwrap"));
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("no bwrap"));
    served.join().unwrap();
}

/// Multi-line proof errors are summarized in a clipped `risk` node with View
/// log and Retry actions, while View log opens a scrollable `ui/view/open`
/// window with every unclipped line intact.
#[tokio::test]
async fn problems_node_exposes_actions_and_opens_unclipped_multiline_log() {
    let long_tail = "x".repeat(600);
    let compiler_err = format!(
        "error[E0308]: mismatched types\n --> src/lib.rs:12:5\n  |\n12 |     \"hello\"\n  |     ^^^^^^^ {long_tail}"
    );
    let node = problems_node(std::slice::from_ref(&compiler_err));
    assert_eq!(node["kind"], "risk");
    assert_eq!(node["tags"], json!([PROOFS_TAG, "risk"]));
    assert_eq!(node["actions"][0]["id"], PROOF_LOG_ACTION_ID);
    assert_eq!(node["actions"][1]["id"], PROOF_RETRY_ACTION_ID);
    let body = node["body"].as_str().unwrap();
    assert!(body.chars().count() <= MAX_NODE_BODY_CHARS);
    assert!(body.contains("error[E0308]: mismatched types"), "{body}");

    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let open = tokio::spawn({
        let host = host.clone();
        let errors = vec![compiler_err.clone()];
        async move { open_log_view(&host, 5, &errors).await }
    });
    let req = rx.recv().await.unwrap();
    assert_eq!(req["method"], methods::UI_OPEN);
    assert_eq!(req["params"]["title"], "Proof log · Review 5");
    let lines = req["params"]["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0][0]["text"], "error[E0308]: mismatched types");
    assert_eq!(lines[0][0]["style"], "error");
    assert!(
        lines[4][0]["text"].as_str().unwrap().contains(&long_tail),
        "log window must preserve unclipped lines beyond 512 chars"
    );
    host.complete(&json!({ "jsonrpc": "2.0", "id": req["id"], "result": { "view": 11 } }));
    open.await.unwrap();
}

/// Triggering `proof-log` and `proof-retry` through `Tests::action` opens the
/// stored log and re-runs proofs without reopening the review.
#[tokio::test]
async fn proof_log_and_retry_flow_actions_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let listener = DaemonSocket::bind(dir.path().join(DEFAULT_SOCKET_NAME)).unwrap();
    let served = std::thread::spawn(move || {
        for attempt in 0..2 {
            let (stream, _) = listener.accept_verified().unwrap();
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
    let first = rx.recv().await.unwrap();
    assert_eq!(first["method"], methods::UI_FLOW_UPDATE);
    assert_eq!(
        first["params"]["upsertNodes"][0]["id"],
        PROOF_PROBLEMS_NODE_ID
    );
    host.complete(&json!({ "jsonrpc": "2.0", "id": first["id"], "result": null }));

    // Trigger View log -> opens scrollable `ui/view/open` window.
    tests.action(&host, &json!({ "flow": 42, "action": PROOF_LOG_ACTION_ID }));
    let view = rx.recv().await.unwrap();
    assert_eq!(view["method"], methods::UI_OPEN);
    assert_eq!(view["params"]["lines"].as_array().unwrap().len(), 2);
    host.complete(&json!({ "jsonrpc": "2.0", "id": view["id"], "result": { "view": 7 } }));

    // Trigger Retry -> re-runs proofs and removes `proof-problems` on success.
    tests.action(
        &host,
        &json!({ "flow": 42, "action": PROOF_RETRY_ACTION_ID }),
    );
    let again = rx.recv().await.unwrap();
    assert_eq!(again["method"], methods::UI_FLOW_UPDATE);
    host.complete(&json!({ "jsonrpc": "2.0", "id": again["id"], "result": null }));
    let passed = rx.recv().await.unwrap();
    assert_eq!(passed["method"], methods::UI_FLOW_UPDATE);
    assert_eq!(
        passed["params"]["removeNodes"],
        json!([PROOF_PROBLEMS_NODE_ID])
    );
    host.complete(&json!({ "jsonrpc": "2.0", "id": passed["id"], "result": null }));
    served.join().unwrap();
}

#[test]
fn the_proof_log_shows_hidden_characters() {
    let lines = log_lines(&["error: a\u{1b}[2J\u{202e}b\n\tnext".to_owned()]);
    let text: Vec<&str> = lines.iter().map(|line| line[0].text.as_str()).collect();
    assert_eq!(text, ["error: a\\u001b[2J\\u202eb", "    next"]);
}
