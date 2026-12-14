//! Request/answer matching between the plugin and Ruvi.

use serde_json::json;

use super::*;

#[tokio::test]
async fn request_gets_the_answer_with_its_id() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let call = tokio::spawn({
        let host = host.clone();
        async move { host.request::<_, Value>("editor/state", &json!({})).await }
    });
    let sent = rx.recv().await.unwrap();
    assert_eq!(sent["method"], "editor/state");
    host.complete(&json!({ "jsonrpc": "2.0", "id": sent["id"], "result": { "ok": true } }));
    assert_eq!(call.await.unwrap(), Ok(json!({ "ok": true })));
}

#[tokio::test]
async fn ruvi_error_is_passed_on_with_its_code() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let call = tokio::spawn({
        let host = host.clone();
        async move { host.request::<_, Value>("review/propose", &json!({})).await }
    });
    let sent = rx.recv().await.unwrap();
    host.complete(&json!({ "id": sent["id"], "error": { "code": -32010, "message": "denied" } }));
    let err = call.await.unwrap().unwrap_err();
    assert_eq!(
        err,
        HostError {
            code: -32010,
            message: "denied".into()
        }
    );
}

#[tokio::test]
async fn request_fails_when_ruvi_is_gone() {
    let (tx, rx) = mpsc::unbounded_channel();
    drop(rx);
    let host = Host::new(tx);
    let err = host
        .request::<_, Value>("editor/state", &json!({}))
        .await
        .unwrap_err();
    assert!(err.message.contains("gone"), "{err}");
}

#[test]
fn respond_carries_the_error_code() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    host.respond(
        &json!(7),
        Err(HostError {
            code: -32601,
            message: "nope".into(),
        }),
    );
    let sent = rx.try_recv().unwrap();
    assert_eq!(sent["id"], 7);
    assert_eq!(sent["error"]["code"], -32601);
}
