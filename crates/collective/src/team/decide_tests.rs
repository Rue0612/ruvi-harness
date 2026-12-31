//! What the user decides about a stuck task.

use super::tests::{failure, team, working};
use super::{ChangeError, GoalState, TaskState, Team, TeamError, Why};
use crate::plan::Plan;

/// `store` got its two agents, and both gave up.
fn stuck() -> Team {
    let mut team = working();
    team.spent("store", 88);
    team.close("store", "claude-1", Why::SameFailure(failure("left: 1")))
        .unwrap();
    team.start("store", "claude-2").unwrap();
    team.spent("store", 40);
    team.close("store", "claude-2", Why::Limit).unwrap();
    team
}

/// The plan as text, with `from` as `to`.
fn text(team: &Team, from: &str, to: &str) -> String {
    let text = team.plan().to_toml().unwrap();
    assert!(text.contains(from), "{text}");
    text.replacen(from, to, 1)
}

#[test]
fn each_agent_that_gave_up_says_what_it_spent() {
    let team = stuck();
    let closed = team.work("store").unwrap().closed();
    let spent: Vec<_> = closed.iter().map(|closed| closed.tokens).collect();
    assert_eq!(spent, [Some(88), Some(40)]);
}

#[test]
fn a_task_left_out_takes_those_that_come_after_it() {
    let mut team = stuck();
    team.start("view", "claude-3").unwrap();
    assert_eq!(team.built_on("store"), ["docs"]);
    assert_eq!(team.leave_out("store"), Ok(Vec::new()));
    assert_eq!(team.state("store"), Some(TaskState::LeftOut));
    assert_eq!(team.state("docs"), Some(TaskState::LeftOut));
    assert_eq!(team.state("view"), Some(TaskState::Working), "goes on");
    team.passed("view", "claude-3").unwrap();
    team.accept("view").unwrap();
    assert_eq!(team.goal_state(), GoalState::Done);
    assert_eq!(team.retry("store"), Err(TeamError::NotStuck));
}

#[test]
fn a_task_left_out_takes_those_that_use_what_it_writes() {
    let mut team = Team::new(Plan::from_toml(Plan::EXAMPLE).unwrap()).unwrap();
    team.start("save-tokens", "claude-1").unwrap();
    team.start("show-tokens", "claude-2").unwrap();
    team.close("save-tokens", "claude-1", Why::Stopped).unwrap();
    assert_eq!(team.leave_out("save-tokens").unwrap(), ["claude-2"]);
    assert_eq!(team.state("show-tokens"), Some(TaskState::LeftOut));
    assert_eq!(
        team.passed("show-tokens", "claude-2"),
        Err(TeamError::NotItsAgent)
    );
}

#[test]
fn what_the_user_accepted_is_never_left_out() {
    let mut team = team();
    team.start("view", "claude-1").unwrap();
    team.close("view", "claude-1", Why::Stopped).unwrap();
    assert_eq!(team.leave_out("store"), Err(TeamError::NotStuck));
    team.start("store", "claude-2").unwrap();
    team.passed("store", "claude-2").unwrap();
    team.accept("store").unwrap();
    team.leave_out("view").unwrap();
    assert_eq!(team.state("store"), Some(TaskState::Done));
}

#[test]
fn a_stuck_task_gets_another_text_and_no_agent() {
    let mut team = stuck();
    let new = text(&team, "Do store", "Keep them in the file");
    team.change_task("store", &new).unwrap();
    assert_eq!(team.plan().tasks[0].goal, "Keep them in the file");
    assert_eq!(team.state("store"), Some(TaskState::Stuck), "you start it");
    team.retry("store").unwrap();
    assert_eq!(team.ready(), ["store", "view"]);
}

#[test]
fn nothing_but_the_stuck_task_can_change() {
    let mut team = stuck();
    let before = team.plan().clone();
    for (from, to, what) in [
        ("Do view", "Do more", "not task `view`"),
        ("Show the tokens", "Another", "not the goal"),
        ("id = \"view\"", "id = \"views\"", ""),
    ] {
        let new = text(&team, from, to);
        let Err(ChangeError::Text(problems)) = team.change_task("store", &new) else {
            panic!("`{to}` was taken");
        };
        assert!(problems[0].message.contains(what), "{problems:?}");
    }
    let new = text(&team, "Do view", "Do more");
    let Err(ChangeError::Text(problems)) = team.change_task("store", &new) else {
        panic!("taken");
    };
    let line = new.lines().nth(problems[0].line - 1).unwrap();
    assert_eq!(line, "id = \"view\"");
    assert_eq!(*team.plan(), before);
    let same = text(&team, "Do view", "Do view");
    let not_stuck = team.change_task("view", &same);
    assert_eq!(not_stuck, Err(ChangeError::Team(TeamError::NotStuck)));
}

#[test]
fn a_task_cannot_wait_for_one_that_was_left_out() {
    let mut team = stuck();
    team.start("view", "claude-3").unwrap();
    team.close("view", "claude-3", Why::Stopped).unwrap();
    team.leave_out("store").unwrap();
    let new = text(&team, "id = \"view\"", "id = \"view\"\n#");
    let at = new.rfind("after = []").unwrap();
    let new = format!("{}after = [\"store\"]{}", &new[..at], &new[at + 10..]);
    let Err(ChangeError::Text(problems)) = team.change_task("view", &new) else {
        panic!("it would wait for ever");
    };
    assert!(
        problems[0].message.contains("you left it out"),
        "{problems:?}"
    );
}

#[test]
fn the_text_of_a_plan_is_the_same_plan() {
    let plan = Plan::from_toml(Plan::EXAMPLE).unwrap();
    let text = plan.to_toml().unwrap();
    assert_eq!(Plan::read(&text).unwrap(), plan);
    assert!(text.contains("code = \"\"\"\n"), "{text}");
}
