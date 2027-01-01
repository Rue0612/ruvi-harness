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
            ("chat/place", json!({ "worktree": "/wt" })),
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

/// Also when its worktree is gone: the agent gets a new one once it starts.
#[tokio::test]
async fn an_old_chat_without_its_worktree_opens_without_its_agent() {
    let mut rig = Rig::new(&[], &[gone()]).await;
    rig.choose().await;
    let tab = rig.take(methods::TAB_OPEN, &json!({ "tab": TAB })).await;
    assert_eq!(
        (&tab["title"], &tab["root"]),
        (&json!("Chat claude-1"), &json!("/wt"))
    );
    rig.take(methods::UI_INPUT_OPEN, &json!({ "input": 8 }))
        .await;
    rig.take(methods::CHAT_PENDING, &Value::Null).await;
    loop {
        let (method, params) = rig.next(&Value::Null).await;
        if method == methods::CHAT_APPEND {
            assert_eq!(params["blocks"][0]["text"], "Fix it");
            break;
        }
    }
    assert!(!rig.was_asked("chat/continue"));
}

/// `:harness chat` and its key open the list of the home, reusing the float.
#[tokio::test]
async fn the_command_and_the_key_list_the_chats() {
    let mut rig = Rig::new(&[], &[]).await;
    for (i, (name, args)) in [("Harness", "chat"), ("HarnessChat", "")]
        .into_iter()
        .enumerate()
    {
        rig.plugin.handle(&json!({ "id": 5, "method": "command/run",
            "params": { "name": name, "args": args } }));
        rig.ruvi.skip().await;
        let expected = if i == 0 {
            home_methods::UI_OPEN
        } else {
            home_methods::UI_UPDATE
        };
        let view = rig.take(expected, &json!({ "view": VIEW })).await;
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

/// Why a chat does not open is told, and no tab opens.
#[tokio::test]
async fn a_chat_with_no_place_says_why() {
    let nowhere = ("chat/place", json!({}));
    let mut rig = Rig::new(&[], &[gone(), nowhere]).await;
    rig.choose().await;
    let told = rig.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(
        told["message"],
        "claude-1: the daemon does not say where its chat is"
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
    rig.plugin.open_home(About::Agent, false);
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
    for (i, (method, params)) in [
        (home_methods::HOME_ACTION, menu),
        (home_methods::UI_INPUT_KEY, boxed),
    ]
    .into_iter()
    .enumerate()
    {
        rig.plugin
            .handle(&json!({ "method": method, "params": params }));
        let expected = if i == 0 {
            home_methods::UI_OPEN
        } else {
            home_methods::UI_UPDATE
        };
        loop {
            let (called, view) = rig.ruvi.next(&json!({ "view": VIEW })).await;
            if called == expected {
                assert_eq!(view["title"], "Chats");
                break;
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sign_in_command_opens_list_and_targeted_agent() {
    let sign_ins = json!([
        { "agent": "claude", "name": "Claude", "program": "Claude Code", "keptIn": "/k1" },
        { "agent": "codex", "name": "Codex", "program": "Codex CLI", "keptIn": "/k2" }
    ]);
    let mut rig = Rig::new(&[], &[("sign_in/list", json!({ "signIns": sign_ins }))]).await;
    rig.plugin
        .handle(&json!({ "id": 10, "method": "command/run",
        "params": { "name": "Harness", "args": "sign-in" } }));
    rig.ruvi.skip().await;
    let opened = rig.take(home_methods::UI_OPEN, &json!({ "view": 7 })).await;
    assert_eq!(opened["title"], "Sign-ins");

    rig.plugin
        .handle(&json!({ "id": 11, "method": "command/run",
        "params": { "name": "Harness", "args": "sign-in codex" } }));
    rig.ruvi.skip().await;
    let updated = rig.take(home_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], 7);
    assert_eq!(updated["title"], "Set up Codex for the agents");
}

#[cfg(unix)]
#[tokio::test]
async fn notifications_command_opens_and_reuses_float() {
    let saved = json!(ruvi_harnessd::notices::Saved::default());
    let mut rig = Rig::new(&[], &[("notice/list", saved)]).await;
    rig.plugin.handle(&json!({
        "id": 12,
        "method": "command/run",
        "params": { "name": "Harness", "args": "notifications" }
    }));
    rig.ruvi.skip().await;
    let opened = rig.take(home_methods::UI_OPEN, &json!({ "view": 9 })).await;
    assert_eq!(opened["title"], "Notify me when");

    rig.plugin.handle(&json!({
        "id": 13,
        "method": "command/run",
        "params": { "name": "Harness", "args": "notifications" }
    }));
    rig.ruvi.skip().await;
    let updated = rig.take(home_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], 9);
    assert_eq!(updated["title"], "Notify me when");
}

#[cfg(unix)]
#[tokio::test]
async fn notes_and_commands_commands_open_and_reuse_floats() {
    let mut rig = Rig::new(
        &[],
        &[
            ("memory/notes", json!({ "notes": [] })),
            ("access/list", json!({ "commands": [] })),
            ("stats/list", json!({ "chats": [] })),
        ],
    )
    .await;

    for (args, view_id, title) in [
        ("notes", 10, "Notes of this project"),
        ("commands", 11, "Commands agents may run here"),
        ("stats", 12, "What the agents used"),
    ] {
        rig.plugin.handle(&json!({
            "id": view_id,
            "method": "command/run",
            "params": { "name": "Harness", "args": args }
        }));
        rig.ruvi.skip().await;
        let opened = rig
            .take(home_methods::UI_OPEN, &json!({ "view": view_id }))
            .await;
        assert_eq!(opened["title"], title);

        rig.plugin.handle(&json!({
            "id": view_id + 100,
            "method": "command/run",
            "params": { "name": "Harness", "args": args }
        }));
        rig.ruvi.skip().await;
        let updated = rig.take(home_methods::UI_UPDATE, &Value::Null).await;
        assert_eq!(updated["view"], view_id);
        assert_eq!(updated["title"], title);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn notes_and_commands_require_the_ui_grant() {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    let mut plugin = Plugin::new(ruvi.host.clone());
    initialize(&mut plugin, &[], dir.path(), &json!("/p"));
    ruvi.skip().await;

    for (id, args) in [(20, "notes"), (21, "commands"), (22, "stats")] {
        plugin.handle(&json!({
            "id": id,
            "method": "command/run",
            "params": { "name": "Harness", "args": args }
        }));
        ruvi.skip().await;
        let logged = ruvi.take(home_methods::LOG, &Value::Null).await;
        assert_eq!(
            logged["message"],
            format!(":harness {args} needs the ui grant")
        );
    }
}
