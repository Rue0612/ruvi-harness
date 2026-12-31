//! Tests for the tool-permission dialog.

use std::time::Duration;

use ruvi_plugin_sdk::protocol::{ChatBlockRef, TabRef, UiConfirmResult};
use serde_json::json;

use super::{ALLOW, DENY, allowed, card, dialog, wait};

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
    let shortcuts: Vec<Option<char>> = params.choices.iter().map(|c| c.shortcut).collect();
    assert_eq!(shortcuts, [Some('d'), None], "no letter allows a tool");
    assert_eq!(params.cancel_id.as_deref(), Some(DENY));
    let wire = serde_json::to_value(&params).unwrap();
    assert_eq!(wire["cancelId"], DENY);
    assert_eq!(wire["kind"], "caution");
    assert_eq!(wire["choices"][0]["shortcut"], "d");
    assert!(wire["choices"][1].get("shortcut").is_none());
}

#[test]
fn the_card_asks_in_the_chat_with_the_whole_call() {
    let at = ChatBlockRef {
        tab: TabRef(3),
        block: 7,
    };
    let input = "{\"command\":\"wc -w README.md\"}";
    let ask = |tool: &str| json!({ "id": "wt-1", "tool": tool, "summary": "wc -w README.md", "input": input });
    let params = card(&ask("shell"), at).unwrap();
    assert_eq!(params.title, "Allow shell?");
    assert_eq!(params.message, format!("wc -w README.md\nInput: {input}"));
    let wire = serde_json::to_value(&params).unwrap();
    assert_eq!(wire["chat"], json!({ "tab": 3, "block": 7 }));
    assert_eq!(wire["cancelId"], DENY);

    let long = "x".repeat(200);
    let params = card(&ask(&long), at).unwrap();
    assert!(params.message.contains(&long), "a cut title hides no name");
    let huge = json!({ "tool": "shell", "input": "y".repeat(3000) });
    assert!(card(&huge, at).is_none());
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
    let pick = |choice: Option<&str>| UiConfirmResult {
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

#[test]
fn maximum_valid_daemon_confirm_params_never_drop_in_dialog() {
    use std::path::PathBuf;

    use ruvi_harnessd::agent_confirm::{BACKEND_LIMIT, INPUT_LIMIT, SUMMARY_LIMIT, confirm_params};
    use ruvi_harnessd::agents::AgentInfo;
    use ruvi_harnessd::backend::permission::PermissionRequest;

    let info = AgentInfo {
        id: "wt-1".to_owned(),
        backend: "b".repeat(BACKEND_LIMIT * 4),
        repo_root: PathBuf::from("/r"),
        worktree: PathBuf::from("/w"),
        branch: "b".to_owned(),
        session_id: "s".to_owned(),
        log: PathBuf::from("/l"),
    };
    let room = INPUT_LIMIT - json!({ "command": "" }).to_string().len();
    let req = PermissionRequest {
        tool: "t".repeat(SUMMARY_LIMIT),
        summary: "s".repeat(SUMMARY_LIMIT * 2),
        input: json!({ "command": "x".repeat(room) }),
    };
    let params = confirm_params(&info, &req, "", Duration::from_secs(300))
        .expect("maximum valid request must be accepted by daemon");
    let shown = dialog(&params).expect("daemon-accepted confirm_params must fit in dialog");
    assert!(shown.message.chars().count() <= super::MESSAGE_LIMIT);
    assert!(shown.message.contains(&"x".repeat(room)));
}

#[test]
fn ask_outcome_is_fail_closed_and_renders_distinct_status_text() {
    use super::AskOutcome;

    assert!(AskOutcome::Allowed.is_allowed());
    assert_eq!(AskOutcome::Allowed.status_text(), "allowed once");

    for (outcome, expected) in [
        (AskOutcome::Denied, "denied by user"),
        (
            AskOutcome::TimedOut { timeout_secs: 300 },
            "timed out after 300s",
        ),
        (
            AskOutcome::TooLong,
            "refused: input exceeded 1500-character limit",
        ),
        (
            AskOutcome::RpcError("host offline".to_owned()),
            "failed: host offline",
        ),
    ] {
        assert!(!outcome.is_allowed(), "{outcome:?}");
        assert!(
            outcome.status_text().starts_with(expected),
            "{outcome:?} -> {}",
            outcome.status_text()
        );
    }
}
