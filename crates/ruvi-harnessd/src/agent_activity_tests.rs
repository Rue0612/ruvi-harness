//! What the map of agents is told about each one.

use std::thread;

use serde_json::Value;

use super::*;

/// Longer than any test takes; only a broken wait gets there.
const LONG: Duration = Duration::from_secs(20);

fn tool(tool: &str, summary: &str) -> AgentEvent {
    AgentEvent::ToolCall {
        tool: tool.to_owned(),
        summary: summary.to_owned(),
    }
}

fn text(text: &str) -> AgentEvent {
    AgentEvent::TextDelta {
        text: text.to_owned(),
    }
}

fn now(activity: &Activity) -> (AgentState, Option<String>) {
    let doing = activity.doing();
    (doing.state, doing.now)
}

#[test]
fn an_agent_works_asks_and_is_idle_again() {
    let activity = Activity::default();
    assert_eq!(activity.doing(), Doing::default());
    let turn = activity.turn("Do not count\n  empty words\n");
    assert_eq!(now(&activity), (AgentState::Working, None));
    activity.saw(&tool("Read", "src/lib.rs"));
    let reads = (AgentState::Working, Some("Read: src/lib.rs".to_owned()));
    assert_eq!(now(&activity), reads);

    let request = PermissionRequest {
        tool: "Bash".to_owned(),
        summary: "cargo test".to_owned(),
        input: Value::Null,
    };
    let asking = activity.asking(&request);
    activity.saw(&text("meanwhile"));
    let asks = (AgentState::Waiting, Some("Bash: cargo test".to_owned()));
    assert_eq!(now(&activity), asks);
    drop(asking);
    assert_eq!(now(&activity), reads);

    activity.saw(&text("Done"));
    assert_eq!(now(&activity).1.as_deref(), Some(WRITING));
    drop(turn);
    assert_eq!(now(&activity), (AgentState::Idle, None));
    let task = activity.doing().task;
    assert_eq!(task.as_deref(), Some("Do not count empty words"));
}

#[test]
fn the_task_is_the_first_message_and_cannot_hide_or_flood() {
    let activity = Activity::default();
    drop(activity.turn("\n \n"));
    assert_eq!(activity.doing().task, None, "nothing was said yet");
    drop(activity.turn(&format!("a\u{202e}b\u{1b}[2J {}", "x".repeat(100_000))));
    drop(activity.turn("second"));
    let task = activity.doing().task.unwrap();
    assert!(task.starts_with("a\\u202eb\\u001b[2J x"), "{task}");
    assert!(task.chars().count() <= TASK_LIMIT + 1, "{task}");
}

#[test]
fn a_chat_that_goes_on_keeps_its_first_message() {
    let activity = Activity::new(Arc::default(), Some("first".to_owned()));
    drop(activity.turn("second"));
    assert_eq!(activity.doing().task.as_deref(), Some("first"));
}

#[test]
fn waiting_ends_with_a_change_and_only_with_one() {
    let changes = Arc::new(Changes::default());
    let activity = Activity::new(Arc::clone(&changes), None);
    let seen = changes.count();
    let waiter = thread::spawn({
        let changes = Arc::clone(&changes);
        move || changes.wait(seen, LONG)
    });
    let _turn = activity.turn("go");
    waiter.join().unwrap();

    activity.saw(&text("one"));
    let seen = changes.count();
    activity.saw(&text("two"));
    assert_eq!(changes.count(), seen, "more text is no news");
    changes.wait(seen, Duration::from_millis(1));
    changes.wait(seen + 1, LONG);
}

#[test]
fn blocked_state_survives_turn_drop_and_notifies_changes() {
    let changes = Arc::new(Changes::default());
    let activity = Activity::new(Arc::clone(&changes), None);
    let turn = activity.turn("Run build");
    let seen = changes.count();
    let waiter = thread::spawn({
        let changes = Arc::clone(&changes);
        move || changes.wait(seen, LONG)
    });
    activity.block(PROXY_KILLED_REASON);
    waiter.join().unwrap();
    assert_eq!(
        now(&activity),
        (AgentState::Blocked, Some(PROXY_KILLED_REASON.to_owned()))
    );
    drop(turn);
    assert_eq!(
        now(&activity),
        (AgentState::Blocked, Some(PROXY_KILLED_REASON.to_owned()))
    );
}
