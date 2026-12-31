//! Tests for turning tool-permission requests into `agent/confirm` asks.

use std::path::PathBuf;
use std::time::Duration;

use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use super::{
    BACKEND_LIMIT, ConfirmContext, DIALOG_LABELS_OVERHEAD, DIALOG_MESSAGE_LIMIT, INPUT_LIMIT,
    SUMMARY_LIMIT, confirm_params, decide,
};
use crate::agent_activity::{Activity, AgentState};
use crate::agents::AgentInfo;
use crate::backend::AgentEvent;
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::peer::{AGENT_CONFIRM, PeerAsk};

const WAIT: Duration = Duration::from_secs(1);

struct FakePeer {
    answer: Option<Value>,
    asked: Vec<(String, Value)>,
}

impl PeerAsk for FakePeer {
    fn notify(&mut self, _method: &str, _params: &Value) {}

    fn ask(&mut self, method: &str, params: &Value, timeout: Duration) -> Option<Value> {
        assert_eq!(timeout, WAIT);
        self.asked.push((method.to_owned(), params.clone()));
        self.answer.clone()
    }
}

fn info() -> AgentInfo {
    AgentInfo {
        id: "wt-1".to_owned(),
        backend: "claude".to_owned(),
        repo_root: PathBuf::from("/r"),
        worktree: PathBuf::from("/w"),
        branch: "b".to_owned(),
        session_id: "s".to_owned(),
        log: PathBuf::from("/l"),
    }
}

fn request() -> PermissionRequest {
    PermissionRequest {
        tool: "Bash".to_owned(),
        summary: "Run: cargo test".to_owned(),
        input: json!({ "command": "cargo test" }),
    }
}

fn run(mode: ExecutionMode, answer: Option<Value>) -> (PermissionDecision, Vec<(String, Value)>) {
    let info = info();
    let ctx = ConfirmContext {
        info: &info,
        mode,
        timeout: WAIT,
        activity: &Activity::default(),
    };
    let mut peer = FakePeer {
        answer,
        asked: Vec::new(),
    };
    let decision = decide(&ctx, Some(&mut peer), &request());
    (decision, peer.asked)
}

#[test]
fn only_an_explicit_yes_allows() {
    let (yes, asked) = run(ExecutionMode::Build, Some(json!({ "allow": true })));
    assert_eq!(yes, PermissionDecision::Allow);
    assert_eq!(asked[0].0, AGENT_CONFIRM);
    assert_eq!(
        asked[0].1,
        json!({
            "id": "wt-1",
            "backend": "claude",
            "tool": "Bash",
            "summary": "Run: cargo test",
            "input": "{\"command\":\"cargo test\"}",
            "reason": "",
            "timeoutSecs": WAIT.as_secs(),
        })
    );
    for answer in [
        None,
        Some(json!({ "allow": false })),
        Some(json!({ "allow": "yes" })),
        Some(json!({})),
    ] {
        assert_eq!(
            run(ExecutionMode::Build, answer).0,
            PermissionDecision::Deny
        );
    }
}

#[test]
fn plan_mode_and_no_client_deny_without_asking() {
    let (plan, asked) = run(ExecutionMode::Plan, Some(json!({ "allow": true })));
    assert_eq!(plan, PermissionDecision::Deny);
    assert_eq!(asked.len(), 0, "plan mode never asks");

    let info = info();
    let ctx = ConfirmContext {
        info: &info,
        mode: ExecutionMode::Build,
        timeout: WAIT,
        activity: &Activity::default(),
    };
    assert_eq!(decide(&ctx, None, &request()), PermissionDecision::Deny);
}

/// Asks about `request` with a client that always says yes.
fn ask_yes(request: &PermissionRequest) -> (PermissionDecision, Vec<Value>) {
    let info = info();
    let ctx = ConfirmContext {
        info: &info,
        mode: ExecutionMode::Build,
        timeout: WAIT,
        activity: &Activity::default(),
    };
    let mut peer = FakePeer {
        answer: Some(json!({ "allow": true })),
        asked: Vec::new(),
    };
    let decision = decide(&ctx, Some(&mut peer), request);
    (decision, peer.asked.into_iter().map(|(_, p)| p).collect())
}

#[test]
fn a_call_the_question_cannot_carry_whole_is_refused_without_asking() {
    let shell = |command: String| PermissionRequest {
        input: json!({ "command": command }),
        ..request()
    };
    let room = INPUT_LIMIT - json!({ "command": "" }).to_string().len();
    let longest = shell("x".repeat(room));
    let (decision, asked) = ask_yes(&longest);
    assert_eq!(decision, PermissionDecision::Allow);
    assert_eq!(asked[0]["input"], longest.input.to_string());

    let too_long = [
        shell("x".repeat(room + 1)),
        // One hidden character takes six once it is shown.
        shell(format!("{}\u{200b}", "x".repeat(room - 5))),
        PermissionRequest {
            tool: "t".repeat(SUMMARY_LIMIT + 1),
            ..request()
        },
        // Without the input, the summary is all there is to read.
        PermissionRequest {
            summary: "s".repeat(SUMMARY_LIMIT + 1),
            input: Value::Null,
            ..request()
        },
    ];
    for request in &too_long {
        let (decision, asked) = ask_yes(request);
        assert_eq!(decision, PermissionDecision::TooLong, "{request:?}");
        assert_eq!(asked.len(), 0, "{request:?}");
    }
}

#[test]
fn a_long_summary_is_cut_next_to_the_whole_input() {
    let (decision, asked) = ask_yes(&PermissionRequest {
        summary: "s".repeat(SUMMARY_LIMIT * 2),
        ..request()
    });
    assert_eq!(decision, PermissionDecision::Allow);
    let summary = asked[0]["summary"].as_str().unwrap();
    assert_eq!(summary.chars().count(), SUMMARY_LIMIT);
    assert!(summary.ends_with('…'));
    assert_eq!(asked[0]["input"], "{\"command\":\"cargo test\"}");
}

#[test]
fn hidden_characters_are_visible_in_every_field() {
    let (_, asked) = ask_yes(&PermissionRequest {
        tool: "Bash\u{202e}".to_owned(),
        summary: "ls\nInput: ls".to_owned(),
        input: json!({ "command": "ls\u{200b}" }),
    });
    assert_eq!(asked[0]["tool"], "Bash\\u202e");
    assert_eq!(asked[0]["summary"], "ls\\u000aInput: ls");
    assert_eq!(asked[0]["input"], "{\"command\":\"ls\\u200b\"}");
}

#[test]
fn maximum_valid_confirm_params_fits_within_dialog_message_limit() {
    let mut agent = info();
    agent.backend = format!("{}\u{200b}", "b".repeat(BACKEND_LIMIT * 3));
    let room = INPUT_LIMIT - json!({ "command": "" }).to_string().len();
    let req = PermissionRequest {
        tool: "t".repeat(SUMMARY_LIMIT),
        summary: "s".repeat(SUMMARY_LIMIT * 2),
        input: json!({ "command": "x".repeat(room) }),
    };
    let params =
        confirm_params(&agent, &req, "", WAIT).expect("maximum valid request must be accepted");
    let backend = params["backend"].as_str().unwrap();
    let tool = params["tool"].as_str().unwrap();
    let summary = params["summary"].as_str().unwrap();
    let input = params["input"].as_str().unwrap();
    assert_eq!(backend.chars().count(), BACKEND_LIMIT);
    assert_eq!(tool.chars().count(), SUMMARY_LIMIT);
    assert_eq!(summary.chars().count(), SUMMARY_LIMIT);
    assert_eq!(input.chars().count(), INPUT_LIMIT);
    let formatted_chars = summary.chars().count()
        + tool.chars().count()
        + input.chars().count()
        + backend.chars().count()
        + DIALOG_LABELS_OVERHEAD;
    assert!(
        formatted_chars <= DIALOG_MESSAGE_LIMIT,
        "{formatted_chars} > {DIALOG_MESSAGE_LIMIT}"
    );
}

/// Notes what the agent's activity says while a question is answered.
struct Watching<'a> {
    activity: &'a Activity,
    keeps: bool,
    seen: Vec<AgentState>,
}

impl PeerAsk for Watching<'_> {
    fn ask(&mut self, _method: &str, _params: &Value, _timeout: Duration) -> Option<Value> {
        self.seen.push(self.activity.doing().state);
        Some(json!({ "allow": true }))
    }

    fn keeps(&self, _method: &str) -> bool {
        self.keeps
    }

    fn notify(&mut self, _method: &str, _params: &Value) {}
}

/// The user's yes was there already, and the agent said that it waits for
/// them while it used it.
#[test]
fn an_agent_waits_only_when_the_user_is_asked_now() {
    let info = info();
    for (keeps, state) in [(false, AgentState::Waiting), (true, AgentState::Working)] {
        let activity = Activity::default();
        let _turn = activity.turn("fix it");
        let ctx = ConfirmContext {
            info: &info,
            mode: ExecutionMode::Build,
            timeout: WAIT,
            activity: &activity,
        };
        let mut peer = Watching {
            activity: &activity,
            keeps,
            seen: Vec::new(),
        };
        let decision = decide(&ctx, Some(&mut peer), &request());
        assert_eq!(decision, PermissionDecision::Allow);
        assert_eq!(peer.seen, [state]);
    }
}

/// Text of the turn before says nothing about a call of this one.
#[test]
fn a_question_has_what_the_agent_wrote_before_the_call_in_this_turn() {
    let info = info();
    let activity = Activity::default();
    let ctx = ConfirmContext {
        info: &info,
        mode: ExecutionMode::Build,
        timeout: WAIT,
        activity: &activity,
    };
    let mut peer = FakePeer {
        answer: None,
        asked: Vec::new(),
    };
    let writes = |text: &str| activity.saw(&AgentEvent::TextDelta { text: text.into() });
    let turn = activity.turn("test it");
    writes("I test the parser.");
    let _ = decide(&ctx, Some(&mut peer), &request());
    writes("All is done.");
    drop(turn);
    let _turn = activity.turn("again");
    let _ = decide(&ctx, Some(&mut peer), &request());
    let reasons: Vec<&Value> = peer
        .asked
        .iter()
        .map(|(_, asked)| &asked["reason"])
        .collect();
    assert_eq!(reasons, ["I test the parser.", ""]);
}
