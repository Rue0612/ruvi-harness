//! From the list of saved chats to a chat that goes on, against a fake
//! daemon.

use super::super::tests::initialize;
use super::*;
use crate::protocol_home::methods as home_methods;
use crate::test_daemon::{Ruvi, fake};

const VIEW: u64 = 5;
const TAB: u64 = 7;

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
        let chat = json!({ "id": "claude-1", "title": "Fix it", "lastUsed": 0, "running": false });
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

/// The agent starts again, its chat shows what it did, and a worktree made
/// again is told.
#[tokio::test]
async fn a_chat_whose_agent_ended_goes_on() {
    let started = json!({ "agent": { "id": "claude-1", "worktree": "/wt" }, "remade": true });
    let mut rig = Rig::new(&[], &[("chat/continue", started)]).await;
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
    let mut rig = Rig::new(&[], &[]).await;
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

#[tokio::test]
async fn map_actions_cancel_stop_and_open_home_for_selected_project() {
    let dir = tempfile::tempdir().unwrap();
    let mut ruvi = Ruvi::new();
    let agents = json!([
        {
            "id": "claude-1",
            "repoRoot": "/other-proj",
            "worktree": "/wt/claude-1",
            "state": "working",
            "task": "Run tests",
            "now": null
        }
    ]);
    let asked = fake(
        dir.path(),
        &[
            ("agent/list", json!({ "agents": agents, "seen": 1 })),
            ("agent/cancel", json!({ "cancelled": "claude-1" })),
            ("agent/stop", json!({ "stopped": { "id": "claude-1" } })),
            ("backend/list", json!({ "backends": [], "last": null })),
            ("worktree/list", json!({ "worktrees": [] })),
            ("chat/list", json!({ "chats": [] })),
        ],
    );
    let mut plugin = Plugin::new(ruvi.host.clone());
    initialize(&mut plugin, &["ui"], dir.path(), &json!("/current-proj"));
    ruvi.skip().await;

    plugin.open_map();
    let open = ruvi
        .take(methods::UI_FLOW_OPEN, &json!({ "flow": 11 }))
        .await;
    let project_node = open["nodes"][0]["id"].as_str().unwrap().to_owned();
    let agent_node = open["nodes"][1]["id"].as_str().unwrap().to_owned();
    // Wait for AgentsMap::open to record Open state.
    tokio::task::yield_now().await;

    // Declining cancel does not call agent/cancel.
    plugin.flow_action(&json!({ "flow": 11, "node": agent_node, "action": "cancel" }));
    let cancel_no = ruvi
        .take(methods::UI_CONFIRM, &json!({ "choice": NOTHING }))
        .await;
    assert_eq!(cancel_no["cancelId"], NOTHING);
    assert_eq!(cancel_no["choices"][0]["id"], NOTHING);
    assert!(cancel_no["choices"][1]["shortcut"].is_null());

    // Confirming cancel calls agent/cancel and notifies.
    plugin.flow_action(&json!({ "flow": 11, "node": agent_node, "action": "cancel" }));
    ruvi.take(methods::UI_CONFIRM, &json!({ "choice": CANCEL }))
        .await;
    loop {
        let (method, params) = ruvi.next(&Value::Null).await;
        if method == methods::UI_NOTIFY {
            assert_eq!(params["message"], "claude-1: cancelled turn");
            break;
        }
    }

    // Declining stop does not call agent/stop.
    plugin.flow_action(&json!({ "flow": 11, "node": agent_node, "action": "stop" }));
    let stop_no = ruvi
        .take(methods::UI_CONFIRM, &json!({ "choice": NOTHING }))
        .await;
    assert_eq!(stop_no["cancelId"], NOTHING);
    assert_eq!(stop_no["choices"][0]["id"], NOTHING);
    assert!(stop_no["choices"][1]["shortcut"].is_null());

    // Confirming stop calls agent/stop and notifies.
    plugin.flow_action(&json!({ "flow": 11, "node": agent_node, "action": "stop" }));
    ruvi.take(methods::UI_CONFIRM, &json!({ "choice": STOP }))
        .await;
    loop {
        let (method, params) = ruvi.next(&Value::Null).await;
        if method == methods::UI_NOTIFY {
            assert_eq!(params["message"], "claude-1: stopped");
            break;
        }
    }

    plugin.flow_action(&json!({ "flow": 11, "node": project_node, "action": "new" }));
    loop {
        let (method, params) = ruvi.next(&json!({ "tab": TAB })).await;
        if method == methods::TAB_OPEN {
            assert_eq!(params["root"], "/other-proj");
            break;
        }
    }

    let called = asked.lock().unwrap().clone();
    assert_eq!(called.iter().filter(|m| *m == "agent/cancel").count(), 1);
    assert_eq!(called.iter().filter(|m| *m == "agent/stop").count(), 1);
}
