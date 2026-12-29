//! Reading Ruvi's documentation, and only with the user's yes.

use tokio::sync::mpsc;

use super::*;

/// Both answers go together, read again for each prompt: the user may have
/// changed a key since the last one.
#[tokio::test]
async fn the_help_comes_with_the_keys() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, access) = (Host::new(tx), HelpAccess::default());
    access.set(&[Capability::Ui, Capability::HelpRead]);
    let call = tokio::spawn({
        let host = host.clone();
        async move { access.fetch(&host).await }
    });
    let topics = json!([{ "name": "splits" }]);
    let keys = json!({ "leader": "<Space>" });
    let answers = [
        (methods::HELP_TOPICS, json!({ "topics": topics })),
        (methods::HELP_KEYS, keys.clone()),
    ];
    for (method, answer) in answers {
        let sent = rx.recv().await.unwrap();
        assert_eq!(sent["method"], method);
        assert_eq!(sent["params"], json!({}));
        host.complete(&json!({ "id": sent["id"], "result": answer }));
    }
    let help = call.await.unwrap();
    assert_eq!(help, Some(json!({ "topics": topics, "keys": keys })));
}

/// Without the grant Ruvi is not even asked, and the daemon learns that it
/// must forget what it had.
#[tokio::test]
async fn without_the_grant_nothing_is_read() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let access = HelpAccess::default();
    access.set(&[Capability::EditorRead]);
    assert_eq!(access.fetch(&Host::new(tx)).await, Some(Value::Null));
    assert!(rx.recv().await.is_none());
}

/// A Ruvi that fails to answer changes nothing in the daemon.
#[tokio::test]
async fn a_failure_sends_nothing() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, access) = (Host::new(tx), HelpAccess::default());
    access.set(&[Capability::HelpRead]);
    let call = tokio::spawn({
        let host = host.clone();
        async move { access.fetch(&host).await }
    });
    let sent = rx.recv().await.unwrap();
    host.complete(&json!({ "id": sent["id"], "error": { "code": -32603, "message": "no" } }));
    assert_eq!(call.await.unwrap(), None);
}
