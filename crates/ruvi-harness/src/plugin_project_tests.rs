//! `:Harness` and `:HarnessNew`, against a fake Ruvi and a fake daemon.

use std::path::Path;

use ruvi_plugin_sdk::protocol::methods;
use serde_json::{Value, json};

use super::super::tests::initialize;
use super::*;
use crate::test_daemon::{Ruvi, fake};

const HOME: u64 = 5;
const HOME_BOX: u64 = 6;
const CHAT: u64 = 7;

struct Rig {
    plugin: Plugin,
    ruvi: Ruvi,
    _dir: tempfile::TempDir,
}

impl Rig {
    async fn new(is_there: bool) -> Self {
        let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
        let project = json!({ "isThere": is_there, "agent": "claude", "model": "opus" });
        let backends = json!({ "backends": [{ "id": "codex", "kind": "driver" }] });
        let home_facts = json!({
            "backends": [{ "id": "codex", "kind": "driver" }],
            "last": null,
            "agents": [],
            "models": { "default": null, "chats": null },
            "limits": null,
            "notices": null,
            "projectAi": { "agent": "claude", "model": "opus" },
            "worktrees": null,
            "commands": null,
            "notes": null,
            "chats": null,
        });
        fake(
            dir.path(),
            &[
                ("project_chat/open", project),
                ("home/facts", home_facts),
                ("backend/list", backends),
                ("chat/place", json!({ "worktree": "/wt" })),
                ("chat/read", json!({ "blocks": [], "next": null })),
            ],
        );
        let mut plugin = Plugin::new(ruvi.host.clone());
        initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
        // The answer to `initialize`.
        ruvi.skip().await;
        Self {
            plugin,
            ruvi,
            _dir: dir,
        }
    }

    async fn run(&mut self, name: &str) {
        self.plugin
            .handle(&json!({ "id": 5, "method": "command/run",
            "params": { "name": name, "args": "" } }));
        self.ruvi.skip().await;
    }

    /// The next `method`, answered with `result`. Others are answered with
    /// nothing.
    async fn take(&mut self, method: &str, result: &Value) -> Value {
        loop {
            let call = self.ruvi.call().await;
            if call["method"] == method {
                self.ruvi.answer(&call, result);
                return call["params"].clone();
            }
            self.ruvi.answer(&call, &Value::Null);
        }
    }

    /// The actions of the keys of the home that opens.
    async fn home(&mut self, placeholder: &str) -> Vec<String> {
        let tab = self.take(methods::TAB_OPEN, &json!({ "tab": HOME })).await;
        assert_eq!(tab["home"], true);
        let input = json!({ "input": HOME_BOX });
        let input = self.take(methods::UI_INPUT_OPEN, &input).await;
        assert_eq!(input["placeholder"], placeholder);
        // The home knows its box once it read the answer.
        tokio::task::yield_now().await;
        let keys = input["keys"].as_array().unwrap().iter();
        keys.map(|key| key["action"].as_str().unwrap().to_owned())
            .collect()
    }

    fn submit(&mut self, text: &str) {
        let params = json!({ "input": HOME_BOX, "text": text });
        self.plugin
            .handle(&json!({ "method": methods::UI_INPUT_SUBMIT, "params": params }));
    }
}

const FOR_PROJECT: &str = project::PLACEHOLDER;
const FOR_AGENT: &str = "What should the agent do?";

#[tokio::test]
async fn harness_goes_to_the_chat_of_the_project() {
    let mut rig = Rig::new(true).await;
    rig.run("Harness").await;
    let tab = rig.take(methods::TAB_OPEN, &json!({ "tab": CHAT })).await;
    assert_eq!(
        (&tab["title"], &tab["root"], &tab["chat"]),
        (&json!("Project chat"), &json!("/p"), &json!(true))
    );
    rig.take(methods::UI_INPUT_OPEN, &json!({ "input": 8 }))
        .await;
    rig.take(methods::UI_INPUT_STATUS, &Value::Null).await;
    // It opens once.
    rig.run("Harness").await;
    let went = rig.take(methods::TAB_FOCUS, &Value::Null).await;
    assert_eq!(went["tab"], CHAT);
}

#[tokio::test]
async fn the_first_message_is_written_in_the_start_screen() {
    let mut rig = Rig::new(false).await;
    rig.run("Harness").await;
    assert_eq!(rig.home(FOR_PROJECT).await, ["chats"]);
    let status = loop {
        let update = rig.take(methods::HOME_UPDATE, &Value::Null).await;
        if update["status"].as_array().unwrap().len() > 1 {
            break update;
        }
    };
    assert_eq!(status["status"][0]["text"], "Project chat");
    assert_eq!(status["status"][2]["text"], "claude · opus");
    let agent = &status["menu"][0];
    assert_eq!(
        (&agent["key"], &agent["kind"]),
        (&json!("n"), &json!("action"))
    );

    rig.submit("What is this?");
    let tab = rig.take(methods::TAB_OPEN, &json!({ "tab": CHAT })).await;
    assert_eq!(tab["title"], "Project chat");
    rig.take(methods::UI_INPUT_OPEN, &json!({ "input": 8 }))
        .await;
    // In any order: they come from two tasks.
    let (mut said, mut closed) = (Value::Null, Value::Null);
    while said.is_null() || closed.is_null() {
        let (method, params) = rig.ruvi.next(&Value::Null).await;
        match method.as_str() {
            methods::CHAT_APPEND if said.is_null() => said = params,
            methods::HOME_CLOSE => closed = params,
            _ => {}
        }
    }
    assert_eq!(said["blocks"][0]["text"], "What is this?");
    assert_eq!(closed["tab"], HOME);
}

/// Both from the command and from the menu of the project's start screen.
#[tokio::test]
async fn a_separate_agent_has_its_own_start_screen() {
    let mut rig = Rig::new(true).await;
    rig.run("HarnessNew").await;
    let keys = ["mode", "agent", "chats"];
    assert_eq!(rig.home(FOR_AGENT).await, keys);

    let mut rig = Rig::new(false).await;
    rig.run("Harness").await;
    rig.home(FOR_PROJECT).await;
    let menu = json!({ "tab": HOME, "action": crate::home::NEW_AGENT });
    rig.plugin
        .handle(&json!({ "method": methods::HOME_ACTION, "params": menu }));
    let closed = rig.take(methods::HOME_CLOSE, &Value::Null).await;
    assert_eq!(closed["tab"], HOME);
    assert_eq!(rig.home(FOR_AGENT).await, keys);
}

/// The commands that a key can run exist in the manifest.
#[test]
fn the_manifest_has_both_commands() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ruvi-plugin.toml");
    let manifest = std::fs::read_to_string(manifest).unwrap();
    assert!(manifest.contains(r#"lhs = "<leader>hn", command = "HarnessNew""#));
    assert!(manifest.contains(r#"{ name = "HarnessNew", desc"#));
}
