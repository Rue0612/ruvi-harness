//! Tests for asks that reach the running turn from the agent's MCP socket.

use std::sync::mpsc;
use std::thread;

use serde_json::Value;

use super::*;

fn request(tool: &str) -> PermissionRequest {
    PermissionRequest {
        tool: tool.to_owned(),
        summary: String::new(),
        input: Value::Null,
    }
}

/// Between turns nobody can answer, so the answer is no, at once.
#[test]
fn no_turn_is_a_no() {
    let asks = TurnAsks::default();
    assert_eq!(asks.ask(request("shell")), PermissionDecision::Deny);
    drop(asks.open());
    assert_eq!(asks.ask(request("shell")), PermissionDecision::Deny);
}

/// During a turn each ask gets the answer the turn gave to that ask.
#[test]
fn the_running_turn_answers() {
    let asks = TurnAsks::default();
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        scope.spawn(|| {
            incoming.answer_with(
                |asked| {
                    if asked.tool == "yes" {
                        PermissionDecision::Allow
                    } else {
                        PermissionDecision::Deny
                    }
                },
                |_| None,
            );
        });
        assert_eq!(asks.ask(request("yes")), PermissionDecision::Allow);
        assert_eq!(asks.ask(request("no")), PermissionDecision::Deny);
        drop(open);
    });
}

/// A yes that comes after the turn ended does not count: the command would
/// run outside the turn it was asked in.
#[test]
fn a_yes_after_the_turn_ended_is_a_no() {
    let asks = TurnAsks::default();
    let (open, incoming) = asks.open();
    let (shown, wait_shown) = mpsc::channel();
    let (answer, wait_answer) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(move || {
            incoming.answer_with(
                |_| {
                    shown.send(()).unwrap();
                    wait_answer.recv().unwrap()
                },
                |_| None,
            );
        });
        let asked = scope.spawn(|| asks.ask(request("shell")));
        wait_shown.recv().unwrap();
        drop(open);
        answer.send(PermissionDecision::Allow).unwrap();
        assert_eq!(asked.join().unwrap(), PermissionDecision::Deny);
    });
}

/// A yes to a question still on screen when the agent was stopped does not
/// count, though its turn has not ended yet.
#[test]
fn a_yes_after_the_agent_was_stopped_is_a_no() {
    let asks = TurnAsks::default();
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        scope.spawn(|| {
            incoming.answer_with(
                |_| {
                    asks.stop();
                    PermissionDecision::Allow
                },
                |_| None,
            );
        });
        assert_eq!(asks.ask(request("shell")), PermissionDecision::Deny);
        drop(open);
    });
}

fn team_question() -> TeamQuestion {
    TeamQuestion {
        goal: "Tokens in the list".to_owned(),
        tasks: 2,
        at_once: 1,
        speedup_percent: 100,
    }
}

/// The choice reaches the tool, and never the answer to another question.
#[test]
fn the_running_turn_chooses() {
    let asks = TurnAsks::default();
    assert_eq!(asks.choose(team_question()), None, "no turn runs");
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        scope.spawn(|| {
            incoming.answer_with(
                |_| PermissionDecision::Deny,
                |asked| (*asked == team_question()).then_some(TeamChoice::Team),
            );
        });
        assert_eq!(asks.choose(team_question()), Some(TeamChoice::Team));
        assert_eq!(asks.ask(request("shell")), PermissionDecision::Deny);
        drop(open);
    });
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
                |_| PermissionDecision::Deny,
                |_| {
                    open.take();
                    Some(TeamChoice::OneAgent)
                },
            );
        });
        assert_eq!(asks.choose(team_question()), None);
    });
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        scope.spawn(|| {
            incoming.answer_with(
                |_| PermissionDecision::Deny,
                |_| {
                    asks.stop();
                    Some(TeamChoice::OneAgent)
                },
            );
        });
        assert_eq!(asks.choose(team_question()), None);
        drop(open);
    });
}
