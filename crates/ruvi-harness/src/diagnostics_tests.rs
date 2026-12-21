//! Reading Ruvi's diagnostics and sending them with a prompt.

use serde_json::json;
use tokio::sync::mpsc;

use super::*;

/// Verifies that `fetch` asks Ruvi for every buffer (no `buffer` filter) and
/// hands back the answer's array, so the daemon can pick the worktree's part.
#[tokio::test]
async fn fetch_asks_for_every_buffer() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let call = tokio::spawn({
        let host = host.clone();
        async move { fetch(&host).await }
    });
    let sent = rx.recv().await.unwrap();
    assert_eq!(sent["method"], methods::EDITOR_DIAGNOSTICS);
    assert_eq!(sent["params"], json!({}));
    let list = json!([{ "buffer": 1, "message": "m" }]);
    host.complete(&json!({ "id": sent["id"], "result": { "diagnostics": list } }));
    assert_eq!(call.await.unwrap(), Some(list));
}

/// Verifies that a refusal (no `editor-read` grant) means no diagnostics
/// rather than a failed prompt: the turn still runs, the tool says none.
#[tokio::test]
async fn a_refusal_gives_none() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let call = tokio::spawn({
        let host = host.clone();
        async move { fetch(&host).await }
    });
    let sent = rx.recv().await.unwrap();
    host.complete(&json!({ "id": sent["id"], "error": { "code": -32010, "message": "denied" } }));
    assert_eq!(call.await.unwrap(), None);
}

/// Verifies that only an array is taken from the answer and that `attach`
/// adds it under its key, or leaves the params alone without one.
#[test]
fn entries_and_attach() {
    assert_eq!(entries(json!({ "diagnostics": "x" })), None);
    assert_eq!(entries(json!({})), None);
    let mut params = json!({ "id": "a" });
    attach(&mut params, None);
    assert_eq!(params, json!({ "id": "a" }));
    attach(&mut params, entries(json!({ "diagnostics": [] })));
    assert_eq!(params, json!({ "id": "a", "diagnostics": [] }));
}
