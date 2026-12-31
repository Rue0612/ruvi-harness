//! What the daemon is told when code is accepted, undone and redone.

use std::io::{BufRead as _, BufReader, Write as _};
use std::time::Duration;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;

use super::*;
use crate::review::{Plan, Review, Work};
use crate::review_accepted::Accepted;

const WAIT: Duration = Duration::from_secs(10);
/// Long enough for a call that should not come to come.
const QUIET: Duration = Duration::from_millis(100);

/// The parameters of each call the daemon gets.
fn daemon(dir: &Path) -> UnboundedReceiver<Value> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    let (tx, calls) = unbounded_channel();
    std::thread::spawn(move || {
        while let Ok(mut stream) = listener.accept() {
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["method"], AGENT_ACCEPTED);
            let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": {} });
            writeln!(stream, "{reply}").unwrap();
            if tx.send(request["params"].clone()).is_err() {
                return;
            }
        }
    });
    calls
}

async fn next(calls: &mut UnboundedReceiver<Value>) -> Value {
    timeout(WAIT, calls.recv()).await.unwrap().unwrap()
}

/// A Ruvi whose every buffer holds `text` at version 7.
fn ruvi(text: &'static str) -> Host {
    let (tx, mut sent) = unbounded_channel::<Value>();
    let host = Host::new(tx);
    let answers = host.clone();
    tokio::spawn(async move {
        while let Some(message) = sent.recv().await {
            assert_eq!(message["method"], methods::EDITOR_TEXT);
            let result = json!({ "text": text, "version": 7 });
            answers.complete(&json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }));
        }
    });
    host
}

fn review(dir: &Path) -> Arc<OpenedReview> {
    let mut files = Review::default();
    let before = |path: &str, buffer, text: Option<&str>| Before {
        path: path.to_owned(),
        buffer,
        text: text.map(str::to_owned),
    };
    files.befores = vec![
        before("open.rs", Some(1), Some("old\n")),
        before("new.rs", None, None),
        before("typed.rs", Some(3), Some("old\n")),
        before("rejected.rs", None, Some("old\n")),
        before("gone.rs", None, Some("old\n")),
    ];
    Arc::new(OpenedReview {
        work: Arc::new(Work {
            target: Target {
                socket: dir.join(DEFAULT_SOCKET_NAME).into(),
                project_root: dir.to_path_buf(),
                id: "a-1".to_owned(),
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
        outcomes: crate::outcome::Outcomes::default(),
        mutations: crate::review_mutants::Mutations::default(),
        pull: crate::review_pull_text::Pull::default(),
    })
}

/// Each accepted file is sent as it was before and right after. One the user
/// typed in since is not, and neither is a rejected one. Undoing sends the
/// same texts the other way round, once.
#[tokio::test]
async fn accepted_and_undone_code_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("new.rs"), "created\n").unwrap();
    let (mut calls, shared) = (daemon(dir.path()), Shared::default());
    let new = dir.path().join("new.rs");
    let resolved = json!({ "review": 5, "decision": "partial", "applied": [
        // As the user typed it, from Ruvi's folder.
        { "path": "open.rs", "buffer": 1, "version": 7, "acceptedHunks": 1, "rejectedHunks": 1 },
        { "path": new, "acceptedHunks": 1, "rejectedHunks": 0 },
        { "path": "typed.rs", "buffer": 3, "version": 6, "acceptedHunks": 1, "rejectedHunks": 0 },
        { "path": dir.path().canonicalize().unwrap().join("gone.rs"), "deleted": true,
            "acceptedHunks": 1, "rejectedHunks": 0 },
        { "path": dir.path().join("rejected.rs"), "acceptedHunks": 0, "rejectedHunks": 1 },
    ] });
    shared.accepted(&ruvi("accepted\n"), review(dir.path()), &resolved);
    let call = next(&mut calls).await;
    assert_eq!(call["id"], "a-1");
    let mut files = call["files"].as_array().unwrap().clone();
    files.sort_by_key(|file| file["path"].to_string());
    assert_eq!(
        files,
        [
            json!({ "path": "gone.rs", "before": "old\n", "after": null }),
            json!({ "path": "new.rs", "before": null, "after": "created\n" }),
            json!({ "path": "open.rs", "before": "old\n", "after": "accepted\n" }),
        ]
    );

    let undo = |undone| {
        json!({ "review": 5, "files": [
            { "path": "open.rs", "buffer": 1, "undone": undone },
            { "path": "typed.rs", "buffer": 3, "undone": undone },
        ] })
    };
    shared.undone(&undo(true));
    let back = json!([{ "path": "open.rs", "before": "accepted\n", "after": "old\n" }]);
    assert_eq!(next(&mut calls).await["files"], back);
    shared.undone(&undo(true));
    assert!(timeout(QUIET, calls.recv()).await.is_err());
    shared.undone(&undo(false));
    let again = json!([{ "path": "open.rs", "before": "old\n", "after": "accepted\n" }]);
    assert_eq!(next(&mut calls).await["files"], again);
}

/// Only a plain file of a size that a review can carry is read.
#[tokio::test]
async fn a_file_too_large_for_a_review_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rs");
    let large = std::fs::File::create(&path).unwrap();
    large.set_len(MAX_REVIEW_BYTES as u64 + 1).unwrap();
    let after = text_after(&ruvi(""), &path, &json!({})).await;
    assert_eq!(after.err().as_deref(), Some("file too large"));
}
