//! A chat opened again with work the user has not reviewed.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::chat::{Start, open, tests::start};
use crate::help::HelpAccess;
use crate::models_view::ModelsView;
use crate::sign_in_view::SignInView;
use crate::test_daemon::{Call, Ruvi, fake};
use ruvi_plugin_sdk::protocol::methods;

const ID: &str = "claude-1";
/// Long enough to see that nothing comes.
const QUIET: Duration = Duration::from_millis(500);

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
        ("worktree/get", json!({})),
    ]
}

/// Opens the chat on a daemon whose agent is `state`, and returns what Ruvi
/// was asked until it is `done`, and the methods the daemon was asked.
async fn reopened(state: &str, done: impl Fn(&[Call]) -> bool) -> (Vec<Call>, Vec<String>) {
    reopened_with(state, |_| {}, Start::default(), done).await
}

/// The same, with other answers and another start.
async fn reopened_with(
    state: &str,
    change: impl FnOnce(&mut Vec<(&'static str, Value)>),
    start: Start,
    done: impl Fn(&[Call]) -> bool,
) -> (Vec<Call>, Vec<String>) {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    let worktree = dir.path().join("worktree");
    let mut answers = answers(&worktree, state);
    change(&mut answers);
    let asked = fake(dir.path(), &answers);
    let target = Target {
        id: ID.to_owned(),
        project_root: dir.path().join("project"),
        socket: dir.path().join("daemon.sock").into(),
    };
    let (host, chats) = (
        ruvi.host.clone(),
        Chats::new(
            ruvi.host.clone(),
            &SignInView::default(),
            &ModelsView::default(),
            &HelpAccess::default(),
        ),
    );
    tokio::spawn(async move { open(&host, &chats, target, worktree, start).await });
    let answer = json!({ "tab": 1, "input": 3, "buffers": [], "review": 7 });
    let calls = ruvi.calls(&answer, QUIET, Vec::new(), done).await;
    let asked = asked.lock().unwrap().clone();
    (calls, asked)
}

fn proposed(calls: &[Call]) -> bool {
    let mut calls = calls.iter();
    calls.any(|(method, _)| method == methods::REVIEW_PROPOSE)
}

/// The chat is open, and whatever more it does.
fn opened(calls: &[Call]) -> bool {
    !calls.is_empty()
}

#[tokio::test]
async fn the_unfinished_review_opens_with_the_chat() {
    let updated = |calls: &[Call]| {
        calls.iter().any(|(method, params)| {
            method == methods::CHAT_UPDATE && params["text"] == "Review 7 · 1 file"
        })
    };
    let (calls, _) = reopened("idle", updated).await;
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
}

/// The agent of a team worked in no chat, so it left no lines.
#[tokio::test]
async fn the_work_of_a_team_opens_for_review_in_a_chat_with_no_lines() {
    let start = Start {
        goes_on: true,
        ..start()
    };
    let no_lines = |answers: &mut Vec<_>| {
        answers[0] = ("chat/read", json!({ "blocks": [], "next": null }));
    };
    reopened_with("idle", no_lines, start, proposed).await;
}

/// A team's agent closes when its task waits for review, and a saved chat
/// opens without its agent. Neither costs a place or a turn to review.
#[tokio::test]
async fn a_resting_agent_is_reviewed_without_starting_it() {
    let resting = |answers: &mut Vec<_>| answers[4] = ("agent/list", json!({ "agents": [] }));
    let start = Start {
        asleep: true,
        ..start()
    };
    let (_, asked) = reopened_with("idle", resting, start, proposed).await;
    let woke = ["chat/continue", "agent/create", "agent/prompt"];
    assert!(!asked.iter().any(|m| woke.contains(&&**m)), "{asked:?}");
}

/// Without its list, the daemon may be running a turn.
#[tokio::test]
async fn no_review_opens_while_the_agents_are_unknown() {
    let unknown = |answers: &mut Vec<_>| {
        answers.remove(4);
    };
    let (calls, asked) = reopened_with("idle", unknown, Start::default(), opened).await;
    assert!(!proposed(&calls), "{calls:?}");
    assert!(!asked.contains(&"review/prepare".to_owned()), "{asked:?}");
}

/// The turn that runs ends in its own review.
#[tokio::test]
async fn a_working_agent_is_left_alone() {
    let (calls, asked) = reopened("working", opened).await;
    assert!(!proposed(&calls), "{calls:?}");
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
        socket: dir.path().join("daemon.sock").into(),
    };
    let (host, chats) = (
        ruvi.host.clone(),
        Chats::new(
            ruvi.host.clone(),
            &SignInView::default(),
            &ModelsView::default(),
            &HelpAccess::default(),
        ),
    );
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

/// Without its branch there is no work, and nothing to tell about it.
#[tokio::test]
async fn a_chat_whose_work_is_gone_says_nothing_about_a_review() {
    let gone = |answers: &mut Vec<(&'static str, Value)>| {
        answers.retain(|(method, _)| *method != "worktree/get");
    };
    let (calls, asked) = reopened_with("idle", gone, Start::default(), opened).await;
    assert!(!asked.iter().any(|method| method == "review/prepare"));
    let told = |(method, params): &(String, Value)| {
        method == methods::CHAT_APPEND && params.to_string().contains("did not open")
    };
    assert!(!calls.iter().any(told), "{calls:?}");
}
