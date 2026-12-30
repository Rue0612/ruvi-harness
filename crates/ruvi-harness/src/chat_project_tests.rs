//! The project's chat, against a fake Ruvi and a fake daemon.

use super::*;
use crate::chat::{Start, open};
use crate::test_daemon::{Ruvi, fake_calls};
use ruvi_harnessd::config::KeysConfig;
use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;
use ruvi_plugin_sdk::protocol::methods;
use std::sync::{Arc, Mutex};

const TAB: u64 = 7;
const INPUT: u64 = 8;

fn target(dir: &Path) -> Target {
    Target::of_project(dir.to_owned(), dir.join(DEFAULT_SOCKET_NAME).into())
}

fn ai(model: &str) -> Value {
    json!({ "isThere": true, "agent": "claude", "model": model })
}

fn start() -> Start {
    Start {
        keys: KeysConfig {
            change_model: "<C-a>".to_owned(),
            ..KeysConfig::default()
        },
        goes_on: true,
        asleep: true,
        ..Start::default()
    }
}

/// The chat, open, and all that the daemon is asked.
async fn opened(dir: &Path, chats: Chats) -> (Ruvi, Chats, Arc<Mutex<Vec<Value>>>) {
    let answered = json!({ "text": "It is `/`.", "stopReason": "end_turn" });
    let asked = fake_calls(
        dir,
        &[
            ("project_chat/open", ai("opus")),
            ("chat/read", json!({ "blocks": [], "next": null })),
            ("agent/prompt", answered),
        ],
    );
    let mut ruvi = Ruvi::new();
    let opening = tokio::spawn({
        let (host, chats, target) = (ruvi.host.clone(), chats.clone(), target(dir));
        let worktree = dir.join("wt");
        async move { open(&host, &chats, target, worktree, start()).await }
    });
    let tab = ruvi.take(methods::TAB_OPEN, &json!({ "tab": TAB })).await;
    // The files it names are the user's.
    assert_eq!(tab["root"], json!(dir));
    assert_eq!(tab["title"], "Project chat");
    let input = json!({ "input": INPUT });
    let input = ruvi.take(methods::UI_INPUT_OPEN, &input).await;
    assert_eq!(input["placeholder"], PLACEHOLDER);
    let keys = input["keys"].as_array().unwrap().iter();
    let keys: Vec<&str> = keys.map(|key| key["action"].as_str().unwrap()).collect();
    assert_eq!(keys, ["ai", "limit"], "it has no mode");
    ruvi.take(methods::CHAT_PENDING, &Value::Null).await;
    opening.await.unwrap().unwrap();
    let status = ruvi.take(methods::UI_INPUT_STATUS, &Value::Null).await;
    let status = status["status"].as_array().unwrap();
    assert_eq!(
        (status.len(), &status[0]["text"]),
        (1, &json!("claude · opus"))
    );
    (ruvi, chats, asked)
}

/// Its agent starts in the daemon for each answer, and leaves nothing to
/// review.
#[tokio::test]
async fn a_message_wakes_nobody_and_opens_no_review() {
    let dir = tempfile::tempdir().unwrap();
    let ruvi = Ruvi::new();
    let models = crate::models_view::ModelsView::default();
    let chats = Chats::new(
        ruvi.host.clone(),
        &crate::sign_in_view::SignInView::default(),
        &models,
        &crate::help::HelpAccess::default(),
    );
    let (mut ruvi, chats, asked) = opened(dir.path(), chats).await;
    chats.send(&ruvi.host, INPUT, "Which key searches?", &[]);
    let ended = async {
        loop {
            let (method, params) = ruvi.next(&Value::Null).await;
            let text = params["blocks"][0]["text"].as_str().unwrap_or_default();
            if method == methods::CHAT_APPEND && text.starts_with("Project chat · turn ended") {
                break;
            }
        }
    };
    ended.await;
    chats.finish().await;
    let asked = asked.lock().unwrap();
    let all: Vec<&str> = asked.iter().filter_map(|a| a["method"].as_str()).collect();
    let prompt = asked
        .iter()
        .find(|a| a["method"] == "agent/prompt")
        .unwrap();
    assert_eq!(prompt["params"]["id"], PROJECT_CHAT);
    assert_eq!(prompt["params"]["mode"], "plan");
    for never in [
        "chat/continue",
        "worktree/get",
        "daemon/status",
        "review/prepare",
    ] {
        assert!(!all.contains(&never), "{never}: {all:?}");
    }
}

#[tokio::test]
async fn another_ai_shows_in_the_open_chat() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ruvi, chats, _) = opened(dir.path(), Chats::default()).await;
    let press = |input: u64| json!({ "input": input, "action": CHANGE_AI });
    assert!(chats.asks_project_ai(&press(INPUT)) && !chats.asks_project_ai(&press(TAB)));
    std::fs::remove_file(dir.path().join(DEFAULT_SOCKET_NAME)).unwrap();
    fake_calls(dir.path(), &[("project_chat/open", ai("sonnet"))]);
    chats.project_ai_changed(&ruvi.host).await;
    let status = ruvi.take(methods::UI_INPUT_STATUS, &Value::Null).await;
    assert_eq!(status["status"][0]["text"], "claude · sonnet");
}
