//! Tests for the `ruvi-harness` cancellable request extension over
//! `ruvi_plugin_sdk::tokio::host::Host`.

use ruvi_plugin_sdk::protocol::methods;
use serde_json::json;
use tokio::sync::mpsc;

use super::{CANCEL_REQUEST, Host};

#[tokio::test]
async fn cancel_sends_cancel_notification_and_ignores_late_answer() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let (id, mut answer_rx) = host.start_request(methods::UI_CONFIRM, &json!({})).unwrap();
    let sent = rx.recv().await.unwrap();
    assert_eq!(sent["method"], methods::UI_CONFIRM);
    assert_eq!(sent["id"], id);

    host.cancel(id);
    let cancel = rx.recv().await.unwrap();
    assert_eq!(cancel["method"], CANCEL_REQUEST);
    assert_eq!(cancel["params"], json!({ "id": id }));
    assert!(cancel.get("id").is_none(), "cancel must be a notification");

    // A late answer for the cancelled id is ignored without panicking.
    host.complete(&json!({ "jsonrpc": "2.0", "id": id, "result": { "choice": "allow" } }));
    assert!(answer_rx.try_recv().is_err());
}

#[tokio::test]
async fn close_wakes_pending_cancellable_request() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let (_id, answer_rx) = host.start_request(methods::UI_CONFIRM, &json!({})).unwrap();
    let _sent = rx.recv().await.unwrap();

    host.close();
    assert!(
        answer_rx.await.is_err(),
        "close must drop cancellable waiters"
    );
}
