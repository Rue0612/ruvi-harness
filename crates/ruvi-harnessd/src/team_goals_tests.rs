use std::path::PathBuf;
use std::sync::Arc;

use collective::plan::Plan;
use collective::team::{Failure, Team, Why};
use serde_json::json;

use super::{Goals, NewGoal};
use crate::agent_activity::Changes;

const EXAMPLE: &str = include_str!("../../collective/src/plan/example.toml");

fn goals() -> (Goals, String) {
    let goals = Goals::new(Arc::new(Changes::default()));
    let id = goals.add(NewGoal {
        repo_root: PathBuf::from("/p"),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
        max_tokens: Some(100),
    });
    (goals, id)
}

fn finish(goals: &Goals, id: &str) {
    goals.change(id, |goal| {
        for task in ["save-tokens", "show-tokens"] {
            goal.team.start(task, "claude-1").unwrap();
            goal.team.passed(task, "claude-1").unwrap();
            goal.accept(task).unwrap();
        }
    });
}

#[test]
fn a_goal_is_listed_with_its_tasks() {
    let (goals, id) = goals();
    goals.change(&id, |goal| {
        goal.team.start("save-tokens", "claude-1").unwrap();
        goal.team.spent("save-tokens", 30);
        let why = Why::SameFailure(Failure {
            message: "left: 1".to_owned(),
            at: Some("src/a.rs:1:2".to_owned()),
        });
        goal.team.close("save-tokens", "claude-1", why).unwrap();
        goal.team.start("save-tokens", "claude-2").unwrap();
    });
    let listed = goals.list();
    let goal = &listed[0];
    assert_eq!(goal["id"], "goal-1");
    assert_eq!(goal["repoRoot"], "/p");
    assert_eq!(goal["state"], "running");
    assert_eq!(
        (&goal["done"], &goal["total"], &goal["running"]),
        (&json!(0), &json!(2), &json!(1))
    );
    assert_eq!(
        (&goal["tokens"], &goal["maxTokens"]),
        (&json!(30), &json!(100))
    );
    let task = &goal["tasks"][0];
    assert_eq!(
        (&task["id"], &task["state"], &task["agent"]),
        (&json!("save-tokens"), &json!("working"), &json!("claude-2"))
    );
    assert_eq!(task["test"], "a_chat_adds_up_the_tokens_of_its_turns");
    assert_eq!(
        task["closed"],
        json!([{ "agent": "claude-1", "why": "same_failure",
            "failure": { "message": "left: 1", "at": "src/a.rs:1:2" } }])
    );
    assert_eq!(goal["tasks"][1]["needs"], json!(["ChatTokens"]));
}

#[test]
fn the_code_of_the_tests_is_not_listed() {
    let (goals, _) = goals();
    let listed = json!(goals.list()).to_string();
    assert!(!listed.contains("assert"), "{listed}");
}

#[test]
fn hidden_characters_of_the_plan_are_seen_in_the_list() {
    let text = EXAMPLE.replace("The list of saved", "The\u{200b} list of saved");
    let goals = Goals::new(Arc::new(Changes::default()));
    goals.add(NewGoal {
        repo_root: PathBuf::from("/p"),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(&text).unwrap()).unwrap(),
        max_tokens: None,
    });
    let name = goals.list()[0]["name"].as_str().unwrap().to_owned();
    assert!(name.starts_with("The\\u200b list"), "{name}");
}

#[test]
fn a_finished_goal_stays_until_it_is_read() {
    let (goals, id) = goals();
    assert_eq!(goals.read(Some(&id)), Vec::<String>::new(), "it still runs");
    finish(&goals, &id);
    let listed = goals.list();
    assert_eq!(listed[0]["state"], "done");
    assert!(listed[0]["doneAt"].as_u64().is_some_and(|at| at > 0));
    assert_eq!(goals.read(Some("goal-9")), Vec::<String>::new());
    assert_eq!(goals.read(None), [id]);
    assert_eq!(goals.list().len(), 0);
}

#[test]
fn a_number_is_not_given_twice() {
    let (goals, id) = goals();
    finish(&goals, &id);
    goals.read(None);
    let again = goals.add(NewGoal {
        repo_root: PathBuf::from("/p"),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
        max_tokens: None,
    });
    assert_eq!(again, "goal-2");
}

#[test]
fn a_goal_over_its_tokens_pauses_until_it_gets_more() {
    let (goals, id) = goals();
    let paused = |goals: &Goals| goals.look(&id, |goal| goal.team.paused().is_some());
    goals.change(&id, |goal| goal.spent("save-tokens", 99));
    assert_eq!(paused(&goals), Some(false));
    goals.change(&id, |goal| goal.spent("save-tokens", 1));
    assert_eq!(paused(&goals), Some(true));
    goals.change(&id, |goal| goal.go_on(None));
    assert_eq!(paused(&goals), Some(true), "the limit is the same");
    goals.change(&id, |goal| goal.go_on(Some(200)));
    assert_eq!(paused(&goals), Some(false));
}

#[test]
fn only_a_change_is_told() {
    let changes = Arc::new(Changes::default());
    let goals = Goals::new(Arc::clone(&changes));
    assert_eq!(goals.list().len(), 0);
    goals.look("goal-1", |_| ());
    goals.change("goal-1", |_| ());
    assert_eq!(changes.count(), 0);
}
