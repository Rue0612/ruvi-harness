//! A chat opened again with work the user has not reviewed.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::chat::{Start, open};
use crate::test_daemon::{Ruvi, fake};
use ruvi_plugin_sdk::protocol::methods;

const ID: &str = "claude-1";

/// A daemon whose saved chat has a review line and whose agent is `state`.
fn answers(worktree: &Path, state: &str) -> Vec<(&'static str, Value)> {
    let line = json!({ "writer": "w", "block": 1, "kind": "review", "text": "Review 1 · 1 file" });
    vec![
        ("chat/read", json!({ "blocks": [line], "next": null })),
        ("chat/save", json!({ "saved": true })),
        ("chat/reviewed", json!({})),
        ("daemon/status", json!({ "writePolicy": "review" })),
        (
            "agent/list",
            json!({ "agents": [{ "id": ID, "worktree": worktree, "state": state }] }),
        ),
        (
            "review/prepare",
            json!({
                "base": "b".repeat(40),
                "head": "c".repeat(40),
                "plan": {
                    "changes": [{ "path": "new.rs", "base": null, "baseSha256": null, "text": "x\n" }],
                    "leftOut": [],
                    "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
                },
                "walkthrough": null,
            }),
        ),
    ]
}

/// Opens the chat on a daemon whose agent is `state`, and returns what Ruvi
/// was asked and the methods the daemon was asked.
async fn reopened(state: &str) -> (Vec<(String, Value)>, Vec<String>) {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    let worktree = dir.path().join("worktree");
    let asked = fake(dir.path(), &answers(&worktree, state));
    let target = Target {
        id: ID.to_owned(),
        project_root: dir.path().join("project"),
        socket: dir.path().join("daemon.sock"),
    };
    let (host, chats) = (ruvi.host.clone(), Chats::new(ruvi.host.clone()));
    tokio::spawn(async move { open(&host, &chats, target, worktree, Start::default()).await });
    let mut calls = Vec::new();
    let quiet = Duration::from_millis(500);
    loop {
        let answer = json!({ "tab": 1, "input": 3, "buffers": [], "review": 7 });
        match tokio::time::timeout(quiet, ruvi.next(&answer)).await {
            Ok(call) => calls.push(call),
            Err(_) => break,
        }
    }
    let asked = asked.lock().unwrap().clone();
    (calls, asked)
}

#[tokio::test]
async fn the_unfinished_review_opens_with_the_chat() {
    let (calls, _) = reopened("idle").await;
    let proposed: Vec<_> = calls
        .iter()
        .filter(|(method, _)| method == methods::REVIEW_PROPOSE)
        .collect();
    assert_eq!(proposed.len(), 1, "{calls:?}");
    // The line the chat had for it opens the new review, with no second one.
    let lines: Vec<_> = calls
        .iter()
        .filter(|(method, params)| {
            method == methods::CHAT_APPEND && params["blocks"][0]["kind"] == "review"
        })
        .collect();
    assert_eq!(lines.len(), 1, "{calls:?}");
    let updated = calls.iter().any(|(method, params)| {
        method == methods::CHAT_UPDATE && params["text"] == "Review 7 · 1 file"
    });
    assert!(updated, "{calls:?}");
}

/// The turn that runs ends in its own review.
#[tokio::test]
async fn a_working_agent_is_left_alone() {
    let (calls, asked) = reopened("working").await;
    assert!(
        calls
            .iter()
            .all(|(method, _)| method != methods::REVIEW_PROPOSE),
        "{calls:?}"
    );
    assert!(!asked.contains(&"review/prepare".to_owned()), "{asked:?}");
}

/// The review starts from what the user has reviewed, so a turn may not run
/// beside it.
#[tokio::test]
async fn a_message_sent_while_it_opens_waits() {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    fake(dir.path(), &answers(&dir.path().join("worktree"), "idle"));
    let target = Target {
        id: ID.to_owned(),
        project_root: dir.path().join("project"),
        socket: dir.path().join("daemon.sock"),
    };
    let (host, chats) = (ruvi.host.clone(), Chats::new(ruvi.host.clone()));
    let (opening, worktree) = (chats.clone(), dir.path().join("worktree"));
    let started = host.clone();
    tokio::spawn(async move { open(&started, &opening, target, worktree, Start::default()).await });
    let answer = json!({ "tab": 1, "input": 3, "buffers": [] });
    // The review reads the editor only after the chat is open and held.
    while ruvi.next(&answer).await.0 != methods::EDITOR_STATE {}
    chats.submit(&host, json!({ "input": 3, "text": "hi" }));
    loop {
        let (method, params) = ruvi.next(&answer).await;
        if method == methods::CHAT_APPEND {
            assert_eq!(params["blocks"][0]["text"], "waiting: hi", "{params}");
            break;
        }
    }
}
