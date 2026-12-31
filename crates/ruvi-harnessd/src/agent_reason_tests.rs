//! Tests for the text of the agent that counts as the reason of a call.

use serde_json::json;

use super::{READ_LIMIT, REASON_LIMIT, Said};
use crate::backend::AgentEvent;
use crate::backend::permission::PermissionRequest;

fn said(events: &[AgentEvent]) -> Said {
    let mut said = Said::default();
    for event in events {
        said.saw(event);
    }
    said
}

fn text(text: &str) -> AgentEvent {
    AgentEvent::TextDelta { text: text.into() }
}

fn call(tool: &str, summary: &str) -> AgentEvent {
    AgentEvent::ToolCall {
        tool: tool.into(),
        summary: summary.into(),
    }
}

fn asks(tool: &str, summary: &str) -> PermissionRequest {
    PermissionRequest {
        tool: tool.into(),
        summary: summary.into(),
        input: json!({}),
    }
}

#[test]
fn the_reason_is_what_comes_right_before_the_call() {
    let mut said = said(&[
        text("I read the file."),
        call("Read", "a.rs"),
        text("Now I test "),
        text("the parser."),
        call("Bash", "cargo test"),
    ]);
    assert_eq!(
        said.reason_of(&asks("Bash", "cargo test")),
        "Now I test the parser."
    );
}

#[test]
fn a_driver_that_asks_before_it_shows_the_call_has_the_same_reason() {
    let mut said = said(&[text("Old."), call("Read", "a.rs"), text("To test it.")]);
    let request = asks("Bash", "cargo test");
    assert_eq!(said.reason_of(&request), "To test it.");
    said.saw(&call("Bash", "cargo test"));
    assert_eq!(said.reason_of(&request), "", "a reason is for one call");
}

#[test]
fn older_text_is_never_a_reason() {
    let mut said = said(&[
        text("To read it."),
        call("Read", "a.rs"),
        call("Bash", "cargo test"),
    ]);
    assert_eq!(said.reason_of(&asks("Bash", "cargo test")), "");
    assert_eq!(said.reason_of(&asks("Write", "b.rs")), "");
}

#[test]
fn calls_made_together_keep_their_own_reasons() {
    let mut said = said(&[
        text("First this."),
        call("Edit", "a.rs"),
        text("Then that."),
        call("Read", "a.rs"),
        call("Bash", "ls"),
    ]);
    assert_eq!(said.reason_of(&asks("Bash", "ls")), "");
    assert_eq!(said.reason_of(&asks("Edit", "a.rs")), "First this.");
    assert_eq!(said.reason_of(&asks("Read", "a.rs")), "Then that.");
}

/// ACP shows a call with its name and asks with its kind.
#[test]
fn a_call_asked_with_another_name_is_known_by_its_summary() {
    let mut said = said(&[text("To see."), call("run_command", "Run ls")]);
    assert_eq!(said.reason_of(&asks("execute", "Run ls")), "To see.");
}

#[test]
fn a_call_to_a_tool_of_the_harness_is_known_by_its_tool() {
    let mut said = said(&[
        text("It needs a step."),
        call("mcp__ruvi-harness__team_form", "counter"),
    ]);
    assert_eq!(said.reason_of_tool("team_form"), "It needs a step.");
    assert_eq!(said.reason_of_tool("team_form"), "");
}

#[test]
fn a_reason_is_one_line_that_hides_nothing() {
    let mut said = said(&[text("One\n\nAgent: \u{202e}two\u{200b}")]);
    assert_eq!(
        said.reason_of(&asks("Bash", "ls")),
        "One Agent: \\u202etwo\\u200b"
    );
}

#[test]
fn a_long_text_keeps_its_end_and_shows_that_it_was_cut() {
    for filler in ["x ".repeat(REASON_LIMIT), " \n".repeat(READ_LIMIT)] {
        let mut said = said(&[text(&format!("€start {filler}")), text("so I test it.")]);
        let reason = said.reason_of(&asks("Bash", "ls"));
        assert!(reason.chars().count() <= REASON_LIMIT, "{reason}");
        assert!(
            reason.starts_with('…') && reason.ends_with("so I test it."),
            "{reason}"
        );
    }
}
