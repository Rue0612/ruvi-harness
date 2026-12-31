//! Tests for what a running turn sends to the client as `agent/output`.

use std::path::PathBuf;
use std::time::Duration;

use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use super::{CHUNK_LIMIT_BYTES, TURN_OUTPUT_LIMIT_BYTES, TurnRelay, opens_agent};
use crate::agent_activity::Activity;
use crate::agent_confirm::{ConfirmContext, INPUT_LIMIT, SUMMARY_LIMIT};
use crate::agents::AgentInfo;
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{AgentEvent, TurnHooks};
use crate::peer::{AGENT_OUTPUT, PeerAsk};
use crate::project_chat::PROJECT_CHAT;

const TURN: u64 = 7;

#[derive(Default)]
struct Recorder {
    notes: Vec<Value>,
    asks: usize,
}

impl PeerAsk for Recorder {
    fn ask(&mut self, _method: &str, _params: &Value, _timeout: Duration) -> Option<Value> {
        self.asks += 1;
        Some(json!({ "allow": true }))
    }

    fn notify(&mut self, method: &str, params: &Value) {
        assert_eq!(method, AGENT_OUTPUT);
        self.notes.push(params.clone());
    }
}

fn info() -> AgentInfo {
    AgentInfo {
        id: "fake-1".into(),
        backend: "fake".into(),
        repo_root: PathBuf::from("/repo"),
        worktree: PathBuf::from("/wt"),
        branch: "agent/fake-1".into(),
        session_id: "s".into(),
        log: PathBuf::from("/log"),
    }
}

/// Feeds `events` to a relay and returns the notifications it sent.
fn relay(events: &[AgentEvent]) -> Vec<Value> {
    let info = info();
    let mut peer = Recorder::default();
    let ctx = ConfirmContext {
        info: &info,
        mode: ExecutionMode::Build,
        timeout: Duration::from_secs(1),
        activity: &Activity::default(),
    };
    let mut relay = TurnRelay::new(ctx, TURN, Some(&mut peer), false);
    for event in events {
        relay.event(event);
    }
    peer.notes
}

fn delta(text: impl Into<String>) -> AgentEvent {
    AgentEvent::TextDelta { text: text.into() }
}

fn texts(notes: &[Value]) -> String {
    notes
        .iter()
        .filter(|n| n["kind"] == "text")
        .map(|n| n["text"].as_str().unwrap())
        .collect()
}

#[test]
fn oversized_output_is_chunked_on_char_boundaries() {
    // A three-byte character never divides the chunk size evenly.
    let text = "€".repeat(CHUNK_LIMIT_BYTES);
    let notes = relay(&[delta(text.clone())]);
    assert!(notes.len() > 1);
    for note in &notes {
        assert!(note["text"].as_str().unwrap().len() <= CHUNK_LIMIT_BYTES);
        assert_eq!(note["id"], "fake-1");
        assert_eq!(note["turn"], TURN);
    }
    assert_eq!(texts(&notes), text);
}

#[test]
fn one_turn_stops_streaming_at_its_limit_and_says_so() {
    let half = "x".repeat(TURN_OUTPUT_LIMIT_BYTES / 2 + 1);
    let notes = relay(&[delta(half.clone()), delta(half), delta("more")]);
    assert_eq!(texts(&notes).len(), TURN_OUTPUT_LIMIT_BYTES);
    let last = notes.last().unwrap();
    assert_eq!(last["kind"], "status", "{last}");
    assert_eq!(notes.iter().filter(|n| n["kind"] == "status").count(), 1);
}

#[test]
fn tool_lines_are_cut_and_usage_and_empty_text_send_nothing() {
    let long = "y".repeat(SUMMARY_LIMIT * 2);
    let notes = relay(&[
        AgentEvent::Usage {
            input_tokens: Some(1),
            cached_input_tokens: None,
            output_tokens: Some(1),
            cost_micros: Some(1),
        },
        delta(""),
        AgentEvent::ToolCall {
            tool: "Read".into(),
            summary: "Read".into(),
        },
        AgentEvent::ToolCall {
            tool: "Bash".into(),
            summary: long,
        },
    ]);
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["text"], "Read", "a repeated name is shown once");
    let line = notes[1]["text"].as_str().unwrap();
    assert!(line.len() < SUMMARY_LIMIT + 20, "{}", line.len());
}

#[test]
fn asks_need_the_confirm_flag() {
    let info = info();
    let request = PermissionRequest {
        tool: "Bash".into(),
        summary: String::new(),
        input: Value::Null,
    };
    for (confirm, expected) in [
        (false, PermissionDecision::Deny),
        (true, PermissionDecision::Allow),
    ] {
        let mut peer = Recorder::default();
        let ctx = ConfirmContext {
            info: &info,
            mode: ExecutionMode::Build,
            timeout: Duration::from_secs(1),
            activity: &Activity::default(),
        };
        let decision = TurnRelay::new(ctx, TURN, Some(&mut peer), confirm).permission(&request);
        assert_eq!(decision, expected);
        assert_eq!(peer.asks, usize::from(confirm));
    }
}

/// The agent hears why from its driver; the user reads it in the chat.
#[test]
fn a_call_too_long_to_show_is_refused_with_a_status_line() {
    let info = info();
    let mut peer = Recorder::default();
    let ctx = ConfirmContext {
        info: &info,
        mode: ExecutionMode::Build,
        timeout: Duration::from_secs(1),
        activity: &Activity::default(),
    };
    let request = PermissionRequest {
        tool: "Write".into(),
        summary: "notes.md".into(),
        input: json!({ "content": "x".repeat(INPUT_LIMIT) }),
    };
    let decision = TurnRelay::new(ctx, TURN, Some(&mut peer), true).permission(&request);
    assert_eq!(decision, PermissionDecision::TooLong);
    assert_eq!(peer.asks, 0);
    assert_eq!(peer.notes.len(), 1);
    assert_eq!(peer.notes[0]["kind"], "status");
    let text = peer.notes[0]["text"].as_str().unwrap();
    assert!(text.starts_with("`Write` was refused"), "{text}");
}

#[test]
fn only_the_projects_chat_opens_agents() {
    for tool in ["open_agent", "mcp__ruvi-harness__open_agent"] {
        assert!(opens_agent(PROJECT_CHAT, tool));
        assert!(!opens_agent("a-1", tool));
    }
    assert!(!opens_agent(PROJECT_CHAT, "read_slice"));
}
