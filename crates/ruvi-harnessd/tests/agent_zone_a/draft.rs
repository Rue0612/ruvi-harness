//! From a chat to a team (decision `0038`): an agent proposes a plan, it
//! waits as a draft, and only the user's yes to that text starts its agents.

use ruvi_harnessd::agent_team::TOOL_PROPOSE_TEAM;
use serde_json::{Value, json};

use super::fake_driver::tool_answer;
use super::team::{FIRST, goal_now, on, plan, project, wait_for_no_agent, wait_until};
use super::{BACKEND, call};

/// Prompt that makes the fake driver propose a team.
pub const PROPOSE_PROMPT: &str = "propose a team";

/// What the tool answers. Runs in the agent.
pub fn propose() -> String {
    tool_answer(TOOL_PROPOSE_TEAM, &json!({ "plan": plan() }))
}

pub fn a_proposed_plan_waits_for_the_user() {
    let fx = project();
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor_with(&exe, &json!({ "teams": true }), &json!({}));
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND });
    let agent = call(&sup, "agent/start", &start).unwrap()["agent"]["id"].clone();
    let propose = || {
        let turn = json!({ "repoPath": fx.repo, "id": agent, "prompt": PROPOSE_PROMPT });
        call(&sup, "agent/prompt", &turn).unwrap()["text"].clone()
    };
    let told = propose();
    assert!(told.as_str().unwrap().contains("goal-1"), "{told}");
    let draft = goal_now(&sup);
    assert_eq!((&draft["state"], &draft["by"]), (&json!("draft"), &agent));
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"].as_array().unwrap().len(), 1, "{list}");

    // Nothing starts it but a yes to its own text.
    on(&sup, "team/go_on", &json!({})).unwrap_err();
    on(&sup, "team/approve", &json!({ "hash": "other" })).unwrap_err();
    let read = on(&sup, "team/plan", &json!({})).unwrap();
    assert_eq!(read["hash"], draft["hash"]);
    on(&sup, "team/approve", &json!({ "hash": read["hash"] })).unwrap();
    wait_until(&sup, |goal| {
        let tasks = goal["tasks"].as_array().unwrap();
        let first = tasks.iter().find(|task| task["id"] == FIRST).unwrap();
        first["state"] == "needs_review"
    });
    on(&sup, "team/stop", &json!({})).unwrap();
    call(&sup, "team/read", &json!({})).unwrap();

    propose();
    let draft = goal_now(&sup);
    let no = json!({ "goal": draft["id"], "hash": draft["hash"] });
    call(&sup, "team/refuse", &no).unwrap();
    assert_eq!(goal_now(&sup), Value::Null);
    let stop = json!({ "repoPath": fx.repo, "id": agent });
    call(&sup, "agent/stop", &stop).unwrap();
    wait_for_no_agent(&sup);
    println!("test a_proposed_plan_waits_for_the_user ... ok");
}
