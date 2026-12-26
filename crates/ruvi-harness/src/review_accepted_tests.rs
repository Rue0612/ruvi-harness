use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::Accepted;
use crate::protocol::methods;
use ruvi_plugin_sdk::tokio::host::Host;

/// Only buffers with accepted lines that are still unsaved are sent, with the
/// editor's text; a saved one is forgotten, and other unsaved edits stay out.
#[tokio::test]
async fn only_accepted_code_that_is_not_saved_is_sent() {
    let root = tempfile::tempdir().unwrap();
    for name in ["accepted.rs", "saved.rs", "typing.rs", "rejected.rs"] {
        std::fs::write(root.path().join(name), "old\n").unwrap();
    }
    let accepted = Accepted::default();
    accepted.resolved(&json!({ "review": 1, "decision": "partial", "applied": [
        { "buffer": 1, "acceptedHunks": 2, "rejectedHunks": 1 },
        { "buffer": 2, "acceptedHunks": 1, "rejectedHunks": 0 },
        { "buffer": 4, "acceptedHunks": 0, "rejectedHunks": 1 },
        { "path": "/on/disk.rs", "acceptedHunks": 1, "rejectedHunks": 0 },
    ] }));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let run = tokio::spawn({
        let (host, accepted, root) = (host.clone(), accepted.clone(), root.path().to_owned());
        async move { accepted.unsaved(&host, &root).await }
    });
    let state = rx.recv().await.unwrap();
    assert_eq!(state["method"], methods::EDITOR_STATE);
    host.complete(
        &json!({ "jsonrpc": "2.0", "id": state["id"], "result": { "cwd": root.path(), "buffers": [
            { "buffer": 1, "path": "accepted.rs", "modified": true },
            { "buffer": 2, "path": "saved.rs", "modified": false },
            { "buffer": 3, "path": "typing.rs", "modified": true },
            { "buffer": 4, "path": "rejected.rs", "modified": true },
        ] } }),
    );
    let text = rx.recv().await.unwrap();
    assert_eq!(text["method"], methods::EDITOR_TEXT);
    assert_eq!(text["params"]["buffer"], 1);
    host.complete(&json!({
        "jsonrpc": "2.0", "id": text["id"], "result": { "text": "new\n", "version": 7 },
    }));
    let files: Vec<Value> = run.await.unwrap().unwrap();
    assert_eq!(files, [json!({ "path": "accepted.rs", "text": "new\n" })]);
    assert_eq!(super::lock(&accepted.0).len(), 1);
}
