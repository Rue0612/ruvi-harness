//! What the user decides about a stuck task, against a fake Ruvi and a fake
//! daemon.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::super::tests::initialize;
use super::super::*;
use super::*;
use crate::plan_pages::tests::plan;
use crate::team_map_drafts::EDIT;
use crate::test_daemon::{Ruvi, fake_calls};

fn about(built_on: &[&str]) -> OnTeam {
    let task = json!({ "id": "lua", "goal": "Add Lua", "state": "stuck", "test": "lua_works",
        "builtOn": built_on, "closed": [
            { "agent": "c-1", "why": "limit" },
            { "agent": "c-2", "why": "same_failure", "tokens": 88_000 }] });
    OnTeam {
        root: "/p".into(),
        goal: "goal-1".to_owned(),
        name: "More languages".to_owned(),
        task: serde_json::from_value(task).unwrap(),
        draft: None,
        unread: 0,
    }
}

pub struct Rig {
    plugin: Plugin,
    ruvi: Ruvi,
    calls: Arc<Mutex<Vec<Value>>>,
    _dir: tempfile::TempDir,
}

impl Rig {
    pub async fn new() -> Self {
        let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
        let mut plan = plan();
        plan["text"] = json!("goal = \"g\"\n\n[[task]]\nid = \"lua\"\n");
        plan["hash"] = json!("h");
        let answers = [
            ("team/plan", plan),
            ("team/retry", json!({})),
            ("team/use_fix", json!({})),
            ("team/leave_out", json!({})),
            ("team/pause_agent", json!({})),
            ("team/go_on_agent", json!({})),
            ("team/stop_agent", json!({})),
            ("team/replace_agent", json!({})),
            ("team/write", json!({ "agents": 2 })),
            ("team/change_task", json!({ "hash": "h2", "problems": [] })),
        ];
        let calls = fake_calls(dir.path(), &answers);
        let mut plugin = Plugin::new(ruvi.host.clone());
        initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
        ruvi.skip().await;
        Self {
            plugin,
            ruvi,
            calls,
            _dir: dir,
        }
    }

    pub fn act(&self, about: OnTeam, action: &str) {
        self.write(about, action, "");
    }

    pub fn write(&self, about: OnTeam, action: &str, text: &str) {
        let (action, text) = (action.to_owned(), text.to_owned());
        self.plugin.team_action(about, Wish { action, text });
    }

    pub async fn asked(&mut self, choice: &str) -> Value {
        let choice = json!({ "choice": choice });
        self.ruvi.take("ui/confirm", &choice).await
    }

    fn named(&self, method: &str) -> Option<Value> {
        let calls = self.calls.lock().unwrap();
        let call = calls.iter().find(|call| call["method"] == method);
        call.map(|call| call["params"].clone())
    }

    pub fn count(&self, method: &str) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|call| call["method"] == method).count()
    }

    pub async fn wait_for(&self, method: &str) -> Value {
        loop {
            if let Some(params) = self.named(method) {
                return params;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test]
async fn a_stuck_task_says_what_happened_and_asks() {
    let mut rig = Rig::new().await;
    rig.act(about(&[]), DECIDE);
    let asked = rig.asked(RETRY).await;
    let message = asked["message"].as_str().unwrap();
    assert!(
        message.contains("c-1: it reached its token limit\n"),
        "{message}"
    );
    assert!(message.contains("too many times, 88k tokens"), "{message}");
    assert!(message.contains("Failing: lua_works"), "{message}");
    let ids = asked["choices"].as_array().unwrap().iter();
    let ids: Vec<_> = ids.map(|choice| choice["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [NOTHING, OPEN, EDIT, RETRY, LEAVE_OUT]);
    let on = json!({ "goal": "goal-1", "task": "lua" });
    assert_eq!(rig.wait_for("team/retry").await, on);
}

#[tokio::test]
async fn others_are_left_out_only_after_a_second_yes() {
    let mut rig = Rig::new().await;
    for second in [NOTHING, LEAVE_OUT] {
        rig.act(about(&["zig", "docs"]), DECIDE);
        rig.asked(LEAVE_OUT).await;
        assert_eq!(rig.named("team/leave_out"), None, "not before the yes");
        let asked = rig.asked(second).await;
        assert_eq!(asked["choices"][0]["id"], NOTHING, "selected at first");
        let message = asked["message"].as_str().unwrap();
        assert!(message.contains("2 tasks can't be done"), "{message}");
        assert!(message.contains("zig\ndocs"), "{message}");
    }
    let on = json!({ "goal": "goal-1", "task": "lua" });
    assert_eq!(rig.wait_for("team/leave_out").await, on);

    let mut alone = Rig::new().await;
    alone.act(about(&[]), DECIDE);
    alone.asked(LEAVE_OUT).await;
    alone.wait_for("team/leave_out").await;
}

#[tokio::test]
async fn the_plan_opens_at_the_task_and_a_write_changes_only_it() {
    let mut rig = Rig::new().await;
    rig.act(about(&[]), EDIT);
    let opened = rig.ruvi.take("editor/open", &json!({ "buffer": 1 })).await;
    assert_eq!(opened["line"], 3);
    let path = opened["path"].as_str().unwrap();
    std::fs::write(path, "new").unwrap();
    let written = json!({ "event": "BufWritePost", "path": path, "buffer": 1 });
    // The file is known once its tab opened.
    rig.plugin.texts.saved(&rig.ruvi.host.clone(), &written);
    let sent = rig.wait_for("team/change_task").await;
    let wanted = json!({ "goal": "goal-1", "task": "lua", "hash": "h", "text": "new" });
    assert_eq!(sent, wanted);
}

#[tokio::test]
async fn another_text_for_the_task_is_read_and_used() {
    let mut rig = Rig::new().await;
    let fixed = || {
        let mut on = about(&[]);
        on.task.as_mut().unwrap().fix = Some("f".to_owned());
        on
    };
    rig.act(fixed(), DECIDE);
    let asked = rig.asked(READ_FIX).await;
    let message = asked["message"].as_str().unwrap();
    assert!(message.contains("You did not read it."), "{message}");
    assert_eq!(asked["choices"][0]["id"], NOTHING, "selected at first");
    let named = rig.wait_for("team/plan").await;
    assert_eq!(named, json!({ "goal": "goal-1", "fix": "lua" }));
    let pages = rig.ruvi.take("ui/open", &json!({ "view": 5 })).await;
    assert!(pages["title"].as_str().unwrap().contains("More languages"));
    assert_eq!(rig.named("team/use_fix"), None, "not before the yes");

    rig.act(fixed(), DECIDE);
    rig.asked(USE_FIX).await;
    let yes = json!({ "goal": "goal-1", "task": "lua", "hash": "f" });
    assert_eq!(rig.wait_for("team/use_fix").await, yes);
}
