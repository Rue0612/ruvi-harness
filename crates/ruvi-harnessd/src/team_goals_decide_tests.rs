use std::path::PathBuf;

use collective::plan::Plan;
use collective::team::{Team, Why};
use serde_json::json;

use super::{DraftError, Goal};
use crate::team_goals::list::Others;

/// `save-tokens` is stuck, and `show-tokens` uses what it writes.
fn stuck() -> Goal {
    let mut team = Team::new(Plan::from_toml(Plan::EXAMPLE).unwrap()).unwrap();
    team.start("save-tokens", "claude-1").unwrap();
    let why = Why::Stopped;
    team.close("save-tokens", "claude-1", why).unwrap();
    Goal::new(PathBuf::from("/p"), "claude".to_owned(), team, None)
}

fn listed(goal: &Goal) -> serde_json::Value {
    goal.to_json("goal-1", |_| Others::default())
}

#[test]
fn a_stuck_task_says_what_would_go_with_it() {
    let mut goal = stuck();
    let tasks = listed(&goal)["tasks"].clone();
    assert_eq!(tasks[0]["builtOn"], json!(["show-tokens"]));
    assert_eq!(tasks[1]["builtOn"], json!([]), "only for a stuck one");
    goal.leave_out("save-tokens").unwrap();
    let after = listed(&goal);
    assert_eq!(after["tasks"][1]["state"], "left_out");
    assert_eq!(after["total"], 0);
    assert_eq!(after["state"], "stopped", "nothing was done");
}

#[test]
fn a_goal_without_its_last_open_task_is_done() {
    let mut goal = stuck();
    goal.team.retry("save-tokens").unwrap();
    goal.team.start("save-tokens", "claude-2").unwrap();
    goal.team.passed("save-tokens", "claude-2").unwrap();
    goal.accept("save-tokens").unwrap();
    goal.team.start("show-tokens", "claude-3").unwrap();
    let why = Why::Stopped;
    goal.team.close("show-tokens", "claude-3", why).unwrap();
    goal.leave_out("show-tokens").unwrap();
    let after = listed(&goal);
    assert_eq!(
        (&after["state"], &after["total"]),
        (&json!("done"), &json!(1))
    );
    assert!(goal.is_over() && after["doneAt"].is_u64());
}

#[test]
fn a_change_names_the_text_it_was_made_from() {
    let mut goal = stuck();
    let (text, hash) = goal.text().unwrap();
    let new = text.replace("Add up the tokens", "Count the tokens");
    let other = goal.change_task("save-tokens", "older", &new);
    assert_eq!(other, Err(DraftError::Changed));
    let next = goal.change_task("save-tokens", &hash, &new).unwrap();
    assert_ne!(next, hash);
    assert_eq!(goal.text().unwrap().1, next, "the next write names it");
    let again = goal.change_task("save-tokens", &hash, &text);
    assert_eq!(again, Err(DraftError::Changed));
    let wrong = goal.change_task("save-tokens", &next, "goal = 1");
    assert!(matches!(wrong, Err(DraftError::Invalid(_))), "{wrong:?}");
}
