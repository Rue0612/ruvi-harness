//! The plugin's answers to Ruvi's messages, and one `:Agent` end to end.

use std::process::Command;

use serde_json::json;

use super::*;

fn plugin() -> (Plugin, mpsc::UnboundedReceiver<Value>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Plugin::new(Host::new(tx)), rx)
}

fn initialize(plugin: &mut Plugin, granted: &[&str], data: &std::path::Path, root: &Value) {
    plugin.handle(
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": 1, "ruviVersion": "0.1.0", "name": "ruvi-harness",
        "granted": granted, "dataDir": data, "root": root,
        "config": { "checkpoint_message": "Saved" } } }),
    );
}

#[tokio::test]
async fn initialize_answers_protocol_1_and_subscribes_to_nothing() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, REQUIRED_GRANTS, data.path(), &json!("/p"));
    let answer = rx.recv().await.unwrap();
    assert_eq!(answer["id"], 1);
    assert_eq!(
        answer["result"],
        json!({ "protocolVersion": 1, "subscribe": [] })
    );
    let config = &plugin.session.as_ref().unwrap().config;
    assert_eq!(
        config.checkpoint_message, "Saved",
        "the config table is read"
    );
}

#[tokio::test]
async fn unknown_requests_get_method_not_found() {
    let (mut plugin, mut rx) = plugin();
    plugin.handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ui/key", "params": {} }));
    assert_eq!(rx.recv().await.unwrap()["error"]["code"], METHOD_NOT_FOUND);
}

#[tokio::test]
async fn missing_grants_are_logged_once_initialized() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &["exec"], data.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "method": "initialized" }));
    let logged = rx.recv().await.unwrap();
    assert_eq!(
        logged["method"], "log",
        "no ui grant, so it goes to the log"
    );
    let message = logged["params"]["message"].as_str().unwrap();
    assert!(message.contains("ui, git-write"), "{message}");
}

#[tokio::test]
async fn shutdown_answers_and_exit_stops_the_loop() {
    let (mut plugin, mut rx) = plugin();
    plugin.handle(&json!({ "id": 2, "method": "shutdown" }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    assert_eq!(plugin.handle(&json!({ "method": "exit" })), Flow::Exit);
}

#[tokio::test]
async fn bad_arguments_answer_at_once_and_explain() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &[], data.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 3, "method": "command/run",
        "params": { "name": "Agent", "args": "start" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let logged = rx.recv().await.unwrap();
    let message = logged["params"]["message"].as_str().unwrap();
    assert!(
        message.starts_with(":Agent: unknown subcommand"),
        "{message}"
    );
}

#[tokio::test]
async fn agent_new_creates_a_worktree_and_says_so() {
    let (mut plugin, mut rx) = plugin();
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "--quiet"][..],
        &["commit", "--quiet", "--allow-empty", "-m", "i"],
    ] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }
    initialize(&mut plugin, &[], &tmp.path().join("data"), &json!(repo));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 4, "method": "command/run",
        "params": { "name": "Agent", "args": "new claude" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let logged = rx.recv().await.unwrap();
    let message = logged["params"]["message"].as_str().unwrap();
    assert_eq!(
        message,
        "claude-1: new worktree on branch ruvi/agent/claude-1"
    );
}
