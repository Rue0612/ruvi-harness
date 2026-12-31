//! Tests for what the project's chat is told of the goal a message is about.

use collective::plan::Plan;
use collective::team::{Call, Team};
use serde_json::json;

use super::*;
use crate::project_chat::PROJECT_CHAT;
use crate::team_goals::{NewDraft, NewGoal};
use crate::test_agent::{Fixture, fixture};

const AGENT: &str = "claude-4";

const EXAMPLE: &str = include_str!("../../../collective/src/plan/example.toml");

fn plan() -> Plan {
    Plan::from_toml(EXAMPLE).unwrap()
}

fn goal(fx: &Fixture, plan: Plan) -> String {
    let new = NewGoal {
        repo_root: fx.repo.clone(),
        backend: "claude".to_owned(),
        team: Team::new(plan).unwrap(),
        max_tokens: None,
        area: None,
    };
    fx.sup.goals.add(new).unwrap()
}

fn task(state: &str, more: &Value) -> Value {
    let mut task = json!({ "id": "a", "goal": "Do a", "state": state });
    let more = more.as_object().unwrap().clone();
    task.as_object_mut().unwrap().extend(more);
    task
}

#[test]
fn a_task_says_what_it_waits_for() {
    let done = task("done", &json!({ "id": "b" }));
    let open = task("working", &json!({ "id": "c" }));
    let all = [done, open];
    let line = |state: &str, more: Value| task_line(&task(state, &more), &all);
    let waits = line("waiting", json!({ "after": ["b", "c"] }));
    assert_eq!(waits, "- task a (\"Do a\") waits for c", "b is done");
    let next = json!({ "waitsFor": [{ "goal": "goal-2", "name": "Other\ngoal" }] });
    assert_eq!(
        line("next", next),
        "- task a (\"Do a\") is next; goes after goal \"Other goal\""
    );
    let asks = json!({ "agent": AGENT, "asks": [
        { "tool": "Edit", "summary": "src/\u{200b}editor.rs", "input": "the whole text" },
    ] });
    assert_eq!(
        line("needs_yes", asks),
        "- task a (\"Do a\") waits for the user's yes; agent claude-4; \
         it wants: Edit src/\\u200beditor.rs"
    );
}

#[test]
fn a_message_about_a_goal_is_told_its_tasks_and_no_other_goals() {
    let fx = fixture();
    let plan = plan();
    let first = plan.tasks[0].id.clone();
    let ids: Vec<String> = plan.tasks.iter().map(|task| task.id.clone()).collect();
    let mut other = plan.clone();
    other.goal = "Another goal".to_owned();
    let id = goal(&fx, plan.clone());
    goal(&fx, other);
    fx.sup.goals.change(&id, |goal| {
        goal.team.start(&first, AGENT).unwrap();
        let call = Call {
            tool: "Edit".to_owned(),
            summary: "src/editor.rs".to_owned(),
            input: "SECRET".to_owned(),
            reason: "SECRET".to_owned(),
        };
        goal.team.ask_user(AGENT, call).unwrap();
    });
    let told = fx.sup.subject(&fx.repo, &id).unwrap();
    assert!(told.contains(&format!("goal \"{}\"", plan.goal)), "{told}");
    for id in &ids {
        assert!(told.contains(&format!("- task {id} (")), "{id}: {told}");
    }
    assert!(told.contains("it wants: Edit src/editor.rs"), "{told}");
    assert!(!told.contains("Another goal"), "{told}");
    assert!(!told.contains("SECRET"), "{told}");
}

#[test]
fn a_goal_that_is_gone_or_of_another_project_is_no_subject() {
    let fx = fixture();
    let id = goal(&fx, plan());
    assert!(fx.sup.subject(&fx.repo, "goal-9").is_err());
    assert!(fx.sup.subject(Path::new("/elsewhere"), &id).is_err());
    let prompt = json!({ "id": PROJECT_CHAT, "prompt": "hi", "goal": "goal-9" });
    assert_eq!(fx.call("agent/prompt", &prompt), Err(INVALID_PARAMS));
}

/// It opens as a plan to approve, not as something to talk about.
#[test]
fn a_plan_that_waits_for_the_users_yes_is_no_subject() {
    let fx = fixture();
    let new = NewDraft {
        repo_root: fx.repo.clone(),
        backend: "claude".to_owned(),
        by: AGENT.to_owned(),
        text: EXAMPLE.to_owned(),
    };
    let id = fx.sup.goals.propose(&new, None).unwrap();
    assert_eq!(fx.sup.subject(&fx.repo, &id).unwrap_err().1, STILL_A_PLAN);
}

/// An agent that isn't the project's would answer as if nothing was said.
#[test]
fn only_the_projects_chat_talks_about_a_goal() {
    let fx = fixture();
    let _slot = fx.attach_running_agent();
    let id = goal(&fx, plan());
    let prompt = json!({ "prompt": "hi", "goal": id });
    assert_eq!(fx.call("agent/prompt", &prompt), Err(INVALID_PARAMS));
}
