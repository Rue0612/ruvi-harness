//! From the list of saved chats to a chat that goes on, against a fake
//! daemon.

use super::super::tests::initialize;
use super::*;
use crate::test_daemon::{Ruvi, fake};
use ruvi_plugin_sdk::protocol::methods as home_methods;

const VIEW: u64 = 5;
const TAB: u64 = 7;

/// A worktree that is no longer there.
fn gone() -> (&'static str, Value) {
    let worktree = json!({ "id": "claude-1", "branch": "b", "path": "/wt", "missing": true });
    ("worktree/get", json!({ "worktree": worktree }))
}

struct Rig {
    plugin: Plugin,
    ruvi: Ruvi,
    dir: tempfile::TempDir,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Rig {
    /// A project with one saved chat, whose agent runs if it is among
    /// `running`.
    async fn new(running: &[&str], more: &[(&str, Value)]) -> Self {
        let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
        let worktree = json!({ "id": "claude-1", "branch": "b", "path": "/wt", "missing": false });
        let running = running
            .iter()
            .map(|id| json!({ "id": id, "worktree": "/wt" }));
        let chat = json!({ "id": "claude-1", "title": "Fix it", "lastUsed": 0, "running": false, "backend": "claude" });
        let block = json!({ "writer": "w", "block": 1, "kind": "user", "text": "Fix it" });
        let mut answers = vec![
            ("chat/list", json!({ "chats": [chat] })),
            ("chat/read", json!({ "blocks": [block], "next": null })),
            ("chat/save", json!({ "saved": true })),
            ("worktree/get", json!({ "worktree": worktree })),
            (
                "agent/list",
                json!({ "agents": running.collect::<Vec<_>>() }),
            ),
        ];
        answers.extend_from_slice(more);
        let asked = fake(dir.path(), &answers);
        let mut plugin = Plugin::new(ruvi.host.clone());
        initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
        // The answer to `initialize`.
        ruvi.skip().await;
        Self {
            plugin,
            ruvi,
            dir,
            asked,
        }
    }

    /// Opens the list and presses `<CR>` on its line.
    async fn choose(&mut self) {
        self.plugin.list_chats();
        let view = json!({ "view": VIEW });
        self.ruvi.take(home_methods::UI_OPEN, &view).await;
        // The window is known once its answer was read.
        tokio::task::yield_now().await;
        let key = json!({ "view": VIEW, "action": "open", "line": 0 });
        self.plugin
            .handle(&json!({ "method": home_methods::UI_KEY, "params": key }));
    }

    /// The next call but the one that closes the list.
    async fn next(&mut self, result: &Value) -> (String, Value) {
        loop {
            let (method, params) = self.ruvi.next(result).await;
            if method != home_methods::UI_CLOSE {
                return (method, params);
            }
        }
    }

    async fn take(&mut self, method: &str, result: &Value) -> Value {
        let (called, params) = self.next(result).await;
        assert_eq!(called, method, "{params}");
        params
    }

    fn was_asked(&self, method: &str) -> bool {
        self.asked.lock().unwrap().iter().any(|m| m == method)
    }
}

/// Reading an old chat takes no place: its agent starts with a message.
#[tokio::test]
async fn an_old_chat_opens_without_its_agent() {
    let mut rig = Rig::new(&[], &[]).await;
    rig.choose().await;
    let tab = rig.take(methods::TAB_OPEN, &json!({ "tab": TAB })).await;
    assert_eq!(tab["root"], "/wt");
    rig.take(methods::UI_INPUT_OPEN, &json!({ "input": 8 }))
        .await;
    rig.take(methods::CHAT_PENDING, &Value::Null).await;
    // It says what it ran last, among what else it shows.
    loop {
        let (method, params) = rig.next(&Value::Null).await;
        if method == methods::UI_INPUT_STATUS {
            assert_eq!(params["status"][1]["text"], " · claude");
            break;
        }
    }
    assert!(!rig.was_asked("chat/continue"));
}

/// Without its worktree the agent starts again to make a new one, which the
/// chat tells.
#[tokio::test]
async fn a_chat_without_its_worktree_goes_on() {
    let started = json!({ "agent": { "id": "claude-1", "worktree": "/wt" }, "remade": true });
    let answers = [("chat/continue", started), gone()];
    let mut rig = Rig::new(&[], &answers).await;
    rig.choose().await;
    let told = rig.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(told["message"], "claude-1: starting again…");
    let tab = rig.take(methods::TAB_OPEN, &json!({ "tab": TAB })).await;
    assert_eq!(
        (&tab["title"], &tab["root"]),
        (&json!("Chat claude-1"), &json!("/wt"))
    );
    let input = json!({ "input": 8 });
    rig.take(methods::UI_INPUT_OPEN, &input).await;
    rig.take(methods::CHAT_PENDING, &Value::Null).await;
    let (mut shown, mut told) = (Vec::new(), Vec::new());
    while shown.len() < 2 || told.is_empty() {
        let (method, params) = rig.next(&Value::Null).await;
        match method.as_str() {
            methods::CHAT_APPEND => shown.push(params["blocks"][0]["text"].clone()),
            methods::UI_NOTIFY => told.push(params["message"].clone()),
            _ => {}
        }
    }
    assert_eq!(
        shown,
        [json!("Fix it"), json!(format!("worktree: {REMADE}"))]
    );
    assert_eq!(told, [format!("claude-1: {GOES_ON}")]);
}

/// `:Harness chat` and its key open the list of the home.
#[tokio::test]
async fn the_command_and_the_key_list_the_chats() {
    let mut rig = Rig::new(&[], &[]).await;
    for (name, args) in [("Harness", "chat"), ("HarnessChat", "")] {
        rig.plugin.handle(&json!({ "id": 5, "method": "command/run",
            "params": { "name": name, "args": args } }));
        rig.ruvi.skip().await;
        let view = rig
            .take(home_methods::UI_OPEN, &json!({ "view": VIEW }))
            .await;
        assert_eq!(view["title"], "Chats");
    }
}

/// An agent that runs is not started again, and an open chat is gone to.
#[tokio::test]
async fn a_chat_whose_agent_runs_opens_once() {
    let mut rig = Rig::new(&["claude-1"], &[]).await;
    rig.choose().await;
    rig.take(methods::TAB_OPEN, &json!({ "tab": TAB })).await;
    rig.take(methods::UI_INPUT_OPEN, &json!({ "input": 8 }))
        .await;
    rig.take(methods::CHAT_PENDING, &Value::Null).await;
    // The history and the mode, from two tasks.
    rig.next(&Value::Null).await;
    rig.next(&Value::Null).await;
    rig.choose().await;
    let went = rig.take(methods::TAB_FOCUS, &Value::Null).await;
    assert_eq!(went["tab"], TAB);
    assert!(!rig.was_asked("chat/continue"));
}

/// Why an agent does not start is told, and no tab opens.
#[tokio::test]
async fn a_chat_that_cannot_go_on_says_why() {
    let mut rig = Rig::new(&[], &[gone()]).await;
    rig.choose().await;
    rig.take(methods::UI_NOTIFY, &Value::Null).await;
    let told = rig.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(
        told["message"],
        "claude-1 did not start: no chat/continue here"
    );
    assert!(rig.ruvi.is_quiet() && rig.dir.path().exists());
}

/// An id without a chat starts nothing.
#[tokio::test]
async fn an_unknown_chat_is_said_to_be_one() {
    let mut rig = Rig::new(&[], &[]).await;
    let socket = rig.plugin.session.as_ref().unwrap().socket();
    rig.plugin.chat("claude-9".to_owned(), "/p".into(), socket);
    let told = rig.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(told["level"], "warn");
    assert!(!rig.was_asked("chat/continue"));
}

/// The key in the home's menu and the one in its box open the list.
#[tokio::test]
async fn both_keys_of_the_home_list_the_chats() {
    let mut rig = Rig::new(&[], &[]).await;
    rig.plugin.open_home(false);
    let mut input = 0;
    while input == 0 {
        let answer = json!({ "tab": TAB, "input": 8 });
        if rig.ruvi.next(&answer).await.0 == methods::UI_INPUT_OPEN {
            input = 8;
            tokio::task::yield_now().await;
        }
    }
    let menu = json!({ "tab": TAB, "action": home::CHATS });
    let boxed = json!({ "input": input, "action": home::CHATS });
    for (method, params) in [
        (home_methods::HOME_ACTION, menu),
        (home_methods::UI_INPUT_KEY, boxed),
    ] {
        rig.plugin
            .handle(&json!({ "method": method, "params": params }));
        loop {
            let (called, view) = rig.ruvi.next(&json!({ "view": VIEW })).await;
            if called == home_methods::UI_OPEN {
                assert_eq!(view["title"], "Chats");
                break;
            }
        }
    }
}
