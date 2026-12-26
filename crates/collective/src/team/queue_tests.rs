use super::tests::team;
use super::together_tests::{failure, two_passed};
use super::{TaskState, Why};
use crate::plan::{Item, Task};

const AGENT: &str = "claude-1";

/// A task of another goal that owns `item`.
fn wants(item: &str) -> Task {
    let mut task = team().plan().tasks[0].clone();
    task.owns = vec![Item::parse(item).unwrap()];
    task
}

#[test]
fn the_older_goal_goes_first_when_nobody_started() {
    let task = wants("src/store.rs");
    assert!(team().goes_before(&task, true));
    assert!(!team().goes_before(&task, false));
}

#[test]
fn a_task_keeps_its_turn_until_the_user_accepts_it() {
    let (mut team, task) = (team(), wants("src/store.rs"));
    team.start("store", AGENT).unwrap();
    assert!(team.goes_before(&task, false), "at work");
    team.passed("store", AGENT).unwrap();
    assert!(team.goes_before(&task, false), "in review");
    team.accept("store").unwrap();
    assert!(!team.goes_before(&task, true), "accepted");
}

#[test]
fn a_task_that_cannot_go_on_gives_its_turn_away() {
    let (mut team, task) = (team(), wants("src/store.rs"));
    team.start("store", AGENT).unwrap();
    team.close("store", AGENT, Why::Stopped).unwrap();
    assert!(!team.goes_before(&task, true), "stuck");

    team.pause("no quota");
    assert!(!team.goes_before(&wants("src/view.rs"), true), "paused");
    team.go_on();
    let after_others = wants("src/docs.rs");
    assert!(!team.goes_before(&after_others, true), "still waiting");
}

#[test]
fn only_the_same_code_waits() {
    let mut team = team();
    team.start("store", AGENT).unwrap();
    assert!(team.goes_before(&wants("src/store.rs::Store::save"), false));
    assert!(!team.goes_before(&wants("src/other.rs"), false));
}

/// Its agent is closed, but its work exists and nobody else can see it.
#[test]
fn a_task_tested_with_others_keeps_its_turn() {
    let (mut team, tested) = two_passed();
    let task = wants("src/show.rs");
    assert_eq!(team.state("show"), Some(TaskState::Joining));
    assert!(team.goes_before(&task, false), "waits for the test");
    team.failed_together(&tested, failure());
    assert_eq!(team.state("show"), Some(TaskState::Next));
    assert!(team.goes_before(&task, false), "has to go on");
    team.pause("no quota");
    assert!(team.goes_before(&task, false), "paused, with its work");
}
