//! What the user does with one agent, against a fake Ruvi and a fake daemon.

use super::super::stuck::tests::Rig;
use super::super::*;
use crate::team_map_cards::{GO_ON_AGENT, PAUSE_AGENT, REPLACE, STOP_AGENT, WRITE};

fn about() -> OnTeam {
    let task = json!({ "id": "lua", "goal": "Add Lua", "state": "working", "agent": "c-1" });
    OnTeam {
        root: "/p".into(),
        goal: "goal-1".to_owned(),
        name: "More languages".to_owned(),
        task: serde_json::from_value(task).unwrap(),
        draft: None,
        unread: 0,
    }
}

fn on_agent() -> Value {
    json!({ "goal": "goal-1", "task": "lua", "agent": "c-1" })
}

#[tokio::test]
async fn pausing_an_agent_asks_nothing() {
    let rig = Rig::new().await;
    rig.act(about(), PAUSE_AGENT);
    assert_eq!(rig.wait_for("team/pause_agent").await, on_agent());
    rig.act(about(), GO_ON_AGENT);
    assert_eq!(rig.wait_for("team/go_on_agent").await, on_agent());
}

#[tokio::test]
async fn an_agent_ends_only_after_a_yes() {
    for (action, method) in [
        (STOP_AGENT, "team/stop_agent"),
        (REPLACE, "team/replace_agent"),
    ] {
        let mut rig = Rig::new().await;
        rig.act(about(), action);
        let asked = rig.asked(NOTHING).await;
        assert_eq!(asked["choices"][0]["id"], NOTHING, "selected at first");
        assert!(asked["title"].as_str().unwrap().contains("c-1"), "{asked}");
        assert_eq!(asked["kind"], "caution");
        rig.act(about(), action);
        rig.asked(action).await;
        assert_eq!(rig.wait_for(method).await, on_agent());
        assert_eq!(rig.count(method), 1, "the first answer was no");
    }
}

#[tokio::test]
async fn the_users_text_goes_to_the_whole_goal() {
    let rig = Rig::new().await;
    rig.write(about(), WRITE, "Use tabs.");
    let sent = rig.wait_for("team/write").await;
    assert_eq!(sent, json!({ "goal": "goal-1", "text": "Use tabs." }));
}
