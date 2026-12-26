//! Keys on the map of teams against a fake daemon.

use super::super::tests::initialize;
use super::*;
use crate::test_daemon::{Ruvi, fake};

fn about(state: &str) -> OnTeam {
    let task = json!({ "id": "lua", "goal": "Add Lua", "state": state, "test": "lua_works",
        "agent": null, "closed": [{ "agent": "c-1", "why": "same_failure" }] });
    OnTeam {
        root: "/p".into(),
        goal: "goal-1".to_owned(),
        name: "More languages".to_owned(),
        task: serde_json::from_value(task).unwrap(),
        draft: None,
        unread: 0,
    }
}

fn wish(action: &str) -> Wish {
    Wish {
        action: action.to_owned(),
        text: String::new(),
    }
}

struct Rig {
    plugin: Plugin,
    ruvi: Ruvi,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

impl Rig {
    async fn new() -> Self {
        let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
        let task = json!({ "id": "lua", "goal": "g", "state": "needs_review", "agent": "c-2" });
        let goal = json!({ "id": "goal-1", "name": "n", "repoRoot": "/p", "state": "running",
            "done": 0, "tasks": [task] });
        let asked = fake(
            dir.path(),
            &[
                ("team/stop", json!({})),
                ("team/retry", json!({})),
                ("team/accept", json!({})),
                ("agent/list", json!({ "agents": [], "goals": [goal] })),
            ],
        );
        let mut plugin = Plugin::new(ruvi.host.clone());
        initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
        ruvi.skip().await;
        Self {
            plugin,
            ruvi,
            asked,
            _dir: dir,
        }
    }

    async fn wait_for(&self, method: &str) {
        let has = || self.asked.lock().unwrap().iter().any(|m| m == method);
        while !has() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test]
async fn a_goal_stops_only_after_a_yes() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("working"), wish(STOP));
    let no = json!({ "choice": NOTHING });
    let asked = rig.ruvi.take("ui/confirm", &no).await;
    assert_eq!(asked["cancelId"], NOTHING);
    assert_eq!(asked["choices"][0]["id"], NOTHING, "selected at first");
    rig.plugin.team_action(about("working"), wish(STOP));
    // The no has reached the plugin once the next question comes.
    let yes = json!({ "choice": STOP });
    rig.ruvi.take("ui/confirm", &yes).await;
    rig.wait_for("team/stop").await;
    let stops = rig.asked.lock().unwrap();
    assert_eq!(stops.iter().filter(|m| *m == "team/stop").count(), 1);
}

#[tokio::test]
async fn a_stuck_task_says_what_happened_and_asks() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("stuck"), wish(DECIDE));
    let again = json!({ "choice": RETRY });
    let asked = rig.ruvi.take("ui/confirm", &again).await;
    let message = asked["message"].as_str().unwrap();
    assert!(
        message.contains("c-1: its test failed the same way"),
        "{message}"
    );
    assert!(message.contains("Test: lua_works"), "{message}");
    rig.wait_for("team/retry").await;
}

#[tokio::test]
async fn a_refusal_of_the_daemon_is_told() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("working"), wish(PAUSE));
    let told = rig.ruvi.take("ui/notify", &json!(null)).await;
    assert!(told["message"].as_str().unwrap().contains("team/pause"));
}

/// The review you finished is your yes to the task it is of.
#[tokio::test]
async fn an_accepted_review_accepts_its_task() {
    let rig = Rig::new().await;
    rig.plugin.accepted(("/p".into(), "c-9".to_owned()));
    rig.plugin.accepted(("/p".into(), "c-2".to_owned()));
    rig.wait_for("team/accept").await;
    let asked = rig.asked.lock().unwrap();
    assert_eq!(asked.iter().filter(|m| *m == "team/accept").count(), 1);
}

#[tokio::test]
async fn a_task_is_done_without_a_review_only_after_a_yes() {
    let mut rig = Rig::new().await;
    for choice in [NOTHING, ACCEPT] {
        rig.plugin.team_action(about("needs_review"), wish(ACCEPT));
        let asked = rig
            .ruvi
            .take("ui/confirm", &json!({ "choice": choice }))
            .await;
        assert_eq!(asked["choices"][0]["id"], NOTHING, "selected at first");
        assert!(asked["message"].as_str().unwrap().contains("adds no code"));
    }
    rig.wait_for("team/accept").await;
    let asked = rig.asked.lock().unwrap();
    assert_eq!(asked.iter().filter(|m| *m == "team/accept").count(), 1);
}
