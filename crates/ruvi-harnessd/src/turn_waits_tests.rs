//! Tests for what the user sees of a command that waits, and for the time
//! that a turn does not count.

use std::thread;

use super::*;
use crate::agent_activity::{Activity, AgentState};
use crate::backend::AgentEvent;

const MOMENT: Duration = Duration::from_millis(20);

/// The map shows the wait, also after the agent does something else, and then
/// the last action again.
#[test]
fn a_wait_is_what_the_agent_does_now() {
    let waits = Arc::new(TurnWaits::default());
    let activity = Activity::new(Arc::default(), None, Arc::clone(&waits));
    let _turn = activity.turn("Fix it");
    let command = waits.enter("cargo test\n--now");
    activity.saw(&AgentEvent::TextDelta { text: "ok".into() });
    let doing = activity.doing();
    assert_eq!(doing.state, AgentState::Working);
    assert_eq!(doing.now.as_deref(), Some("in line: cargo test --now"));
    drop(command);
    assert_eq!(activity.doing().now.as_deref(), Some("writing a reply"));
}

/// Regression: an agent whose own commands had all the places could stop the
/// time limit of its turn with one more command.
#[test]
fn time_goes_on_while_a_command_of_the_agent_runs() {
    let waits = Arc::new(TurnWaits::default());
    let runs = waits.runs();
    let _one = waits.enter("cargo test");
    thread::sleep(MOMENT);
    assert_eq!(waits.total(), Duration::ZERO);
    drop(runs);
    thread::sleep(MOMENT);
    let total = waits.total();
    assert!(total >= MOMENT);
    let _runs = waits.runs();
    let total = waits.total();
    thread::sleep(MOMENT);
    assert_eq!(waits.total(), total, "the next one runs");
}

/// Two waits at the same time count once.
#[test]
fn the_time_in_the_line_is_counted_once() {
    let waits = TurnWaits::default();
    assert_eq!(waits.total(), Duration::ZERO);
    let started = Instant::now();
    let one = waits.enter("cargo test");
    let two = waits.enter("cargo check");
    thread::sleep(MOMENT);
    drop(one);
    assert!(waits.total() >= MOMENT, "one still waits");
    drop(two);
    let total = waits.total();
    assert!(total >= MOMENT && total <= started.elapsed());
    thread::sleep(MOMENT);
    assert_eq!(waits.total(), total);
}
