//! What the user does with one agent, or says to all.

use super::steer::MAX_SAID;
use super::tests::{team, working};
use super::{AfterTurn, TaskState, TeamError, Why};

#[test]
fn a_paused_agent_holds_only_its_own_task() {
    let mut team = working();
    team.start("view", "claude-2").unwrap();
    let other = team.pause_agent("store", "claude-2");
    assert_eq!(other, Err(TeamError::NotItsAgent));
    team.pause_agent("store", "claude-1").unwrap();
    assert!(team.is_held("store") && !team.is_held("view"));
    assert_eq!(
        team.state("store"),
        Some(TaskState::Working),
        "its turn ends"
    );
    // It closes by itself, and nobody takes over before the user goes on.
    team.close("store", "claude-1", Why::Limit).unwrap();
    assert_eq!(team.state("store"), Some(TaskState::Paused));
    assert_eq!(team.ready(), [""; 0]);
    team.go_on_with("store").unwrap();
    assert_eq!(team.ready(), ["store"]);
    assert_eq!(team.go_on_with("store"), Err(TeamError::NotPaused));
}

#[test]
fn a_paused_agent_that_waited_for_others_stays_closed() {
    let mut team = working();
    team.park("store", "claude-1");
    team.pause_agent("store", "claude-1").unwrap();
    assert_eq!(team.going_back(), []);
    team.go_on_with("store").unwrap();
    assert_eq!(team.going_back().len(), 1);
}

#[test]
fn a_new_agent_is_never_paused() {
    let mut team = working();
    team.pause_agent("store", "claude-1").unwrap();
    team.replace_agent("store", "claude-1").unwrap();
    assert_eq!(team.ready(), ["store", "view"]);
    let closed = team.work("store").unwrap().closed();
    assert_eq!(
        (&*closed[0].agent, &closed[0].why),
        ("claude-1", &Why::Stopped)
    );
    team.start("store", "claude-3").unwrap();
    assert!(!team.is_held("store"));
}

#[test]
fn the_user_decides_about_the_task_of_a_stopped_agent() {
    let mut team = working();
    assert_eq!(
        team.stop_agent("store", "claude-9"),
        Err(TeamError::NotItsAgent)
    );
    team.stop_agent("store", "claude-1").unwrap();
    assert_eq!(team.state("store"), Some(TaskState::Stuck));

    let mut done = working();
    done.passed("store", "claude-1").unwrap();
    let late = done.replace_agent("store", "claude-1");
    assert_eq!(
        late,
        Err(TeamError::NotItsAgent),
        "its work waits for a review"
    );
}

#[test]
fn what_the_user_says_reaches_those_at_work_and_later_ones() {
    let mut team = team();
    team.start("view", "claude-2").unwrap();
    team.passed("view", "claude-2").unwrap();
    team.start("store", "claude-1").unwrap();
    assert_eq!(team.said_to_all(), None);
    assert_eq!(team.say(" Use tabs. \n"), Ok(1));
    assert_eq!(
        team.state("view"),
        Some(TaskState::NeedsReview),
        "it is done"
    );
    assert!(matches!(team.after_turn("store"), AfterTurn::GoOn(_)));
    let letters = team.take_letters("claude-1").unwrap();
    assert!(
        letters.ends_with("every agent of this goal:\nUse tabs."),
        "{letters}"
    );
    assert_eq!(team.after_turn("store"), AfterTurn::Judge, "read once");
    team.say("And no macros.").unwrap();
    let later = team.said_to_all().unwrap();
    assert!(later.ends_with(":\nUse tabs.\n\nAnd no macros."), "{later}");
}

#[test]
fn the_user_says_neither_nothing_nor_too_much() {
    let mut team = working();
    assert_eq!(team.say(" \n"), Err(TeamError::NothingSaid));
    team.say(&"é".repeat(MAX_SAID)).unwrap();
    assert_eq!(team.say("a"), Err(TeamError::SaidTooMuch));
}
