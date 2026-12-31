//! Answers to a plan against a fake Ruvi and a fake daemon.

use serde_json::Value;

use super::super::super::tests::initialize;
use super::super::*;
use super::*;
use crate::plan_pages::tests::plan;
use crate::team_map_drafts::{ASK, UNDO};
use crate::test_daemon::{Ruvi, fake_calls};

fn about(hash: &str) -> OnTeam {
    let draft = json!({ "by": "c-1", "hash": hash, "pageHash": "p" });
    OnTeam {
        root: "/p".into(),
        goal: "goal-5".to_owned(),
        name: "Inline hints".to_owned(),
        task: None,
        draft: serde_json::from_value(draft).unwrap(),
        unread: 2,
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
    calls: Arc<std::sync::Mutex<Vec<Value>>>,
    _dir: tempfile::TempDir,
}

impl Rig {
    async fn new() -> Self {
        let live_limits = json!({
            "all": {
                "cost": { "used": 1_500_000, "cap": 10_000_000 },
                "tokens": { "used": 250_000, "cap": 2_000_000 },
            },
            "each": {
                "cost": { "cap": null, "fromConfig": false },
                "tokens": { "cap": null, "fromConfig": false },
            },
            "agent": null,
        });
        Self::with_limits(Some(live_limits)).await
    }

    async fn with_limits(live_limits: Option<Value>) -> Self {
        let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
        let mut answers = vec![
            ("team/plan", plan()),
            ("team/approve", json!({})),
            ("team/refuse", json!({})),
            ("team/undo", json!({ "hash": "before" })),
        ];
        if let Some(limits) = live_limits {
            answers.push(("limit/list", limits));
        }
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

    fn named(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let named = calls.iter().filter(|call| call["method"] == method);
        named.map(|call| call["params"].clone()).collect()
    }

    async fn wait_for(&self, method: &str) -> Value {
        loop {
            if let Some(params) = self.named(method).pop() {
                return params;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test]
async fn a_plan_starts_only_after_a_yes_that_names_its_text() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("h"), wish(START));
    let no = json!({ "choice": NOTHING });
    let asked = rig.ruvi.take("ui/confirm", &no).await;
    assert_eq!(asked["choices"][0]["id"], NOTHING, "selected at first");
    assert_eq!(asked["cancelId"], NOTHING);
    let message = asked["message"].as_str().unwrap();
    assert!(
        message.contains("3 tasks, up to 2 agents at once"),
        "{message}"
    );
    assert!(message.contains("You did not read 2 pages"), "{message}");
    rig.plugin.team_action(about("h"), wish(START));
    rig.ruvi
        .take("ui/confirm", &json!({ "choice": START }))
        .await;
    let named = rig.wait_for("team/approve").await;
    assert_eq!(named, json!({ "goal": "goal-5", "hash": "h" }));
    assert_eq!(rig.named("team/approve").len(), 1, "not after the no");
}

/// The question would be about another text than the one on the map.
#[tokio::test]
async fn a_plan_that_changed_meanwhile_is_not_asked_about() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("older"), wish(START));
    let told = rig.ruvi.take("ui/notify", &json!(null)).await;
    assert_eq!(told["message"], CHANGED);
    assert_eq!(rig.named("team/approve"), [json!(null); 0]);
}

#[tokio::test]
async fn a_no_and_an_undo_name_the_text_too() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("h"), wish(REFUSE));
    rig.ruvi
        .take("ui/confirm", &json!({ "choice": REFUSE }))
        .await;
    let named = json!({ "goal": "goal-5", "hash": "h" });
    assert_eq!(rig.wait_for("team/refuse").await, named);
    rig.plugin.team_action(about("h"), wish(UNDO));
    assert_eq!(rig.wait_for("team/undo").await, named);
}

/// The chat can't open here, so the words go nowhere and the plan stays.
#[tokio::test]
async fn without_the_chat_nothing_is_asked_nor_refused() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("h"), wish(ASK));
    rig.ruvi.take("ui/notify", &json!(null)).await;
    rig.plugin.team_action(about("h"), wish(START));
    rig.ruvi
        .take("ui/confirm", &json!({ "choice": ALONE }))
        .await;
    rig.ruvi.take("ui/notify", &json!(null)).await;
    tokio::task::yield_now().await;
    assert_eq!(rig.named("team/refuse"), [json!(null); 0]);
}

/// The words the user wrote, and no words of the plan in their name.
#[test]
fn the_agent_hears_the_user() {
    let told = wants("goal-5", "put both in one task");
    assert!(told.starts_with("Change your draft plan goal-5: put both in one task\n"));
    assert!(told.contains("only `draft` set to `goal-5`"));
}

#[tokio::test]
async fn start_plan_queries_live_daemon_limits_for_tokens_and_usd() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("h"), wish(START));
    let asked = rig
        .ruvi
        .take("ui/confirm", &json!({ "choice": NOTHING }))
        .await;
    assert_eq!(rig.named("limit/list").len(), 1);
    let message = asked["message"].as_str().unwrap();
    assert!(
        message.contains("Limit: 2M tokens, $10.00, shared with every other agent"),
        "{message}"
    );
    assert!(!message.contains("startup defaults"), "{message}");
}

#[tokio::test]
async fn start_plan_falls_back_to_startup_defaults_when_limit_list_fails() {
    let mut rig = Rig::with_limits(None).await;
    rig.plugin.team_action(about("h"), wish(START));
    let asked = rig
        .ruvi
        .take("ui/confirm", &json!({ "choice": NOTHING }))
        .await;
    assert_eq!(rig.named("limit/list").len(), 1);
    let defaults = ruvi_harnessd::config::HarnessConfig::default();
    let expected = format!(
        "Limit: {} tokens, {} (startup defaults), shared with every other agent",
        format_tokens(defaults.max_session_tokens),
        format_usd(defaults.max_session_cost_micros),
    );
    let message = asked["message"].as_str().unwrap();
    assert!(message.contains(&expected), "{message}");
}

/// The AI of the project's chat writes no code, so the user's words have all
/// that the agent it opens has to do.
#[test]
fn one_agent_of_the_projects_chat_gets_all_of_the_plan() {
    let plan: Plan = serde_json::from_value(plan()).unwrap();
    let told = for_one_agent(&plan);
    assert!(told.starts_with(OPEN_ONE), "{told}");
    assert!(told.contains(&plan.goal), "{told}");
    for task in &plan.tasks {
        assert!(told.contains(&format!("- {}: {}", task.id, task.goal)));
        assert!(!told.contains(&task.test.code), "no agent sees its test");
    }
    assert_eq!(its_chat(PROJECT_CHAT), "The project's chat");
    assert_eq!(its_chat("c-1"), "The chat with c-1");
}
