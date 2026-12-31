use std::path::PathBuf;

use collective::plan::Plan;
use collective::team::{Failure, HelpReason, Team, Why};
use serde_json::json;

use super::super::{DraftError, Goal};
use crate::team_goals::list::Others;

const TASK: &str = "save-tokens";
const BY: &str = "a-1";

/// `save-tokens` is stuck: two agents closed because of `why`.
fn stuck(why: &Why) -> Goal {
    let team = Team::new(Plan::from_toml(Plan::EXAMPLE).unwrap()).unwrap();
    let mut goal = Goal::new(PathBuf::from("/p"), "claude".to_owned(), team, None);
    goal.planner.by = Some(BY.to_owned());
    for agent in ["c-1", "c-2"] {
        if goal.team.start(TASK, agent).is_ok() {
            goal.team.close(TASK, agent, why.clone()).unwrap();
        }
    }
    goal
}

fn failure() -> Why {
    Why::SameFailure(Failure {
        message: "left: 0\nright: \u{202e}1".to_owned(),
        at: Some("src/a.rs:3:1".to_owned()),
    })
}

fn changed(goal: &Goal) -> String {
    let (text, _) = goal.text().unwrap();
    text.replace("Add up the tokens", "Count the tokens")
}

fn hash(goal: &Goal) -> String {
    let listed = goal.to_json("goal-1", |_| Others::default());
    listed["tasks"][0]["fix"].as_str().unwrap().to_owned()
}

#[test]
fn a_task_that_failed_wakes_its_planner_once() {
    let mut goal = stuck(&failure());
    let asked = goal.wakes(BY).expect("it is stuck");
    assert_eq!(asked.task, TASK);
    assert!(asked.why.contains("left: 0"), "{}", asked.why);
    assert!(asked.why.contains("src/a.rs:3:1"), "{}", asked.why);
    assert!(!asked.why.contains('\u{202e}'), "{}", asked.why);
    assert!(goal.wakes("a-2").is_none(), "another agent wrote it");
    goal.planner_is_asked(TASK);
    assert!(goal.wakes(BY).is_none());
    // Also when it fails again.
    goal.team.retry(TASK).unwrap();
    goal.team.start(TASK, "c-3").unwrap();
    goal.team.close(TASK, "c-3", Why::Limit).unwrap();
    assert!(goal.wakes(BY).is_none());
}

#[test]
fn only_a_failure_that_another_text_may_mend_wakes_it() {
    for (why, wakes) in [
        (Why::Limit, true),
        (Why::AskedForHelp(HelpReason::TestCannotPass), true),
        (Why::Ended, false),
        (Why::Stopped, false),
        (Why::Unsafe, false),
    ] {
        assert_eq!(stuck(&why).wakes(BY).is_some(), wakes, "{why:?}");
    }
    let mut goal = stuck(&Why::Limit);
    goal.team.pause("you paused it");
    assert!(goal.wakes(BY).is_none(), "the user paused it");
    goal.team.go_on();
    goal.stop();
    assert!(goal.wakes(BY).is_none(), "it is over");
}

#[test]
fn a_new_text_changes_nothing_before_the_yes() {
    let mut goal = stuck(&failure());
    let before = goal.text().unwrap();
    let new = changed(&goal);
    assert_eq!(goal.propose_fix(&new).unwrap(), TASK);
    assert_eq!(goal.text().unwrap(), before);
    assert_eq!(
        goal.team.state(TASK).map(|s| format!("{s:?}")).unwrap(),
        "Stuck"
    );
    let fixed = goal.fixed(TASK).expect("it waits for the user");
    assert!(fixed.task(TASK).unwrap().goal.contains("Count the tokens"));

    let read = hash(&goal);
    assert_eq!(goal.use_fix(TASK, "other"), Err(DraftError::Changed));
    assert_eq!(goal.text().unwrap(), before);
    goal.use_fix(TASK, &read).unwrap();
    assert_eq!(goal.text().unwrap().0, new);
    assert!(goal.team.ready().contains(&TASK), "one more agent");
    assert!(goal.fixed(TASK).is_none(), "it is used up");
    assert!(goal.use_fix(TASK, &read).is_err());
}

#[test]
fn a_new_text_changes_one_stuck_task_alone() {
    let mut goal = stuck(&failure());
    let (text, _) = goal.text().unwrap();
    let wrong = |goal: &mut Goal, text: &str| {
        let problem = goal.propose_fix(text);
        assert!(
            matches!(problem, Err(DraftError::Invalid(_))),
            "{problem:?}"
        );
        assert!(goal.fixed(TASK).is_none());
    };
    wrong(&mut goal, &text);
    wrong(&mut goal, "goal = 1");
    let other = text.replace(
        "id = \"show-tokens\"\ngoal = \"",
        "id = \"show-tokens\"\ngoal = \"Not ",
    );
    assert_ne!(other, text);
    wrong(&mut goal, &other);

    let new = changed(&goal);
    goal.team.retry(TASK).unwrap();
    let late = goal.propose_fix(&new);
    assert_eq!(late, Err(DraftError::NothingStuck));
}

#[test]
fn what_the_user_decides_ends_the_new_text() {
    let mut goal = stuck(&failure());
    let new = changed(&goal);
    goal.propose_fix(&new).unwrap();
    let (text, hash) = goal.text().unwrap();
    let mine = text.replace("Add up the tokens", "Sum the tokens");
    goal.change_task(TASK, &hash, &mine).unwrap();
    assert!(goal.fixed(TASK).is_none(), "the user wrote their own");

    goal.propose_fix(&changed_from(&goal, "Sum")).unwrap();
    goal.team.retry(TASK).unwrap();
    assert!(goal.fixed(TASK).is_none(), "it is not stuck");
    let listed = goal.to_json("goal-1", |_| Others::default());
    assert_eq!(listed["tasks"][0]["fix"], json!(null));
}

fn changed_from(goal: &Goal, word: &str) -> String {
    let (text, _) = goal.text().unwrap();
    text.replace(&format!("{word} the tokens"), "Count the tokens")
}

#[test]
fn a_goal_saved_before_this_has_no_planner() {
    let mut saved = serde_json::to_value(stuck(&failure())).unwrap();
    saved.as_object_mut().unwrap().remove("planner").unwrap();
    let goal: Goal = serde_json::from_value(saved).unwrap();
    assert!(goal.wakes(BY).is_none());
}
