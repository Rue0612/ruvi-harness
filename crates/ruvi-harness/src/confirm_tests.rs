//! Tests for the tool-permission dialog.

use std::time::Duration;

use serde_json::json;

use super::{ALLOW, DENY, allowed, dialog, wait};
use crate::protocol::ConfirmResult;

#[test]
fn the_dialog_names_the_agent_tool_and_input() {
    let params = dialog(&json!({
        "id": "wt-1",
        "backend": "claude",
        "tool": "Bash",
        "summary": "Run: cargo test",
        "input": "{\"command\":\"cargo test\"}",
        "timeoutSecs": 300,
    }))
    .unwrap();
    assert_eq!(params.title, "Agent wt-1: allow Bash?");
    assert_eq!(
        params.message,
        "Run: cargo test\nTool: Bash\nInput: {\"command\":\"cargo test\"}\nAgent: claude"
    );
    let ids: Vec<&str> = params.choices.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, [DENY, ALLOW]);
    assert_eq!(params.cancel_id.as_deref(), Some(DENY));
    let wire = serde_json::to_value(&params).unwrap();
    assert_eq!(wire["cancelId"], DENY);
}

#[test]
fn a_long_title_is_cut_but_the_message_never_is() {
    let ask = |input: usize| {
        dialog(&json!({
            "id": "wt-1",
            "tool": "x".repeat(200),
            "summary": "s".repeat(200),
            "input": "y".repeat(input),
        }))
    };
    let params = ask(1500).unwrap();
    assert_eq!(params.title.chars().count(), 80);
    assert!(params.message.contains(&"y".repeat(1500)));
    assert!(ask(3000).is_none());
}

#[test]
fn only_allow_once_allows() {
    let pick = |choice: Option<&str>| ConfirmResult {
        choice: choice.map(str::to_owned),
    };
    assert!(allowed(&pick(Some(ALLOW))));
    assert!(!allowed(&pick(Some(DENY))));
    assert!(!allowed(&pick(None)));
    assert!(!allowed(&pick(Some("always"))));
}

#[test]
fn the_wait_comes_from_the_daemon() {
    assert_eq!(wait(&json!({ "timeoutSecs": 7 })), Duration::from_secs(7));
    assert_eq!(
        wait(&json!({})),
        ruvi_harnessd::backend::permission::DEFAULT_PERMISSION_TIMEOUT
    );
}
