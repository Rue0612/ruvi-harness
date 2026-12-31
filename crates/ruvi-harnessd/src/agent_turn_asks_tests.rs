//! Tests for asks that reach the running turn from the agent's MCP socket.

use std::thread;

use super::*;

fn team_question() -> TeamQuestion {
    TeamQuestion {
        goal: "Tokens in the list".to_owned(),
        tasks: 2,
        at_once: 1,
        speedup_percent: 100,
    }
}

/// The choice reaches the tool only while a turn runs.
#[test]
fn the_running_turn_chooses() {
    let asks = TurnAsks::default();
    assert_eq!(asks.choose(team_question()), None, "no turn runs");
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        scope.spawn(|| {
            incoming.answer_with(
                |asked| (*asked == team_question()).then_some(TeamChoice::Team),
                |_| {},
            );
        });
        assert_eq!(asks.choose(team_question()), Some(TeamChoice::Team));
        drop(open);
    });
    assert_eq!(asks.choose(team_question()), None, "the turn ended");
}

/// A choice made after the turn ended, or once the agent was stopped, does
/// not count.
#[test]
fn a_late_choice_is_none() {
    let asks = TurnAsks::default();
    let (open, incoming) = asks.open();
    let mut open = Some(open);
    thread::scope(|scope| {
        scope.spawn(|| {
            incoming.answer_with(
                |_| {
                    open.take();
                    Some(TeamChoice::OneAgent)
                },
                |_| {},
            );
        });
        assert_eq!(asks.choose(team_question()), None);
    });
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        scope.spawn(|| {
            incoming.answer_with(
                |_| {
                    asks.stop();
                    Some(TeamChoice::OneAgent)
                },
                |_| {},
            );
        });
        assert_eq!(asks.choose(team_question()), None);
        drop(open);
    });
}

/// A line is shown while a turn runs, and is no question.
#[test]
fn a_line_reaches_the_chat_of_the_turn() {
    let asks = TurnAsks::default();
    asks.tell("before the turn".to_owned());
    let (open, incoming) = asks.open();
    asks.tell("it waits".to_owned());
    drop(open);
    let mut told = Vec::new();
    incoming.answer_with(|_| None, |line| told.push(line.to_owned()));
    assert_eq!(told, ["it waits"]);
}
