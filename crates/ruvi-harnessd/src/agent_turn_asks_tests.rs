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
            incoming.answer_with(|asked| (*asked == team_question()).then_some(TeamChoice::Team));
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
            incoming.answer_with(|_| {
                open.take();
                Some(TeamChoice::OneAgent)
            });
        });
        assert_eq!(asks.choose(team_question()), None);
    });
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        scope.spawn(|| {
            incoming.answer_with(|_| {
                asks.stop();
                Some(TeamChoice::OneAgent)
            });
        });
        assert_eq!(asks.choose(team_question()), None);
        drop(open);
    });
}
