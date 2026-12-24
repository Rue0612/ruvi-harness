//! The choice dialog for an agent's tool-permission ask (`agent/confirm`,
//! harness ADR `0004`): Deny or Allow once, never "always".

use std::time::Duration;

use ruvi_harnessd::backend::permission::{DEFAULT_PERMISSION_TIMEOUT, cut_chars};
use serde_json::Value;

use crate::protocol::{ConfirmChoice, ConfirmParams, ConfirmResult};

/// Choice id that lets the tool run once.
pub const ALLOW: &str = "allow";
/// Choice id that refuses the tool; also what closing the dialog picks.
pub const DENY: &str = "deny";
/// Longest title Ruvi's dialog takes, in characters.
const TITLE_LIMIT: usize = 80;
/// Longest message Ruvi's dialog takes, in characters.
const MESSAGE_LIMIT: usize = 2000;

/// The dialog for one `agent/confirm` ask; `None` when Ruvi's dialog cannot
/// take all of it, which is a no.
#[must_use]
pub fn dialog(ask: &Value) -> Option<ConfirmParams> {
    let field = |name: &str| ask.get(name).and_then(Value::as_str).unwrap_or_default();
    let (id, tool) = (field("id"), field("tool"));
    let mut lines = Vec::new();
    if !field("summary").is_empty() {
        lines.push(field("summary").to_owned());
    }
    lines.push(format!("Tool: {tool}"));
    if !field("input").is_empty() {
        lines.push(format!("Input: {}", field("input")));
    }
    lines.push(format!("Agent: {}", field("backend")));
    let message = lines.join("\n");
    if message.chars().count() > MESSAGE_LIMIT {
        return None;
    }
    Some(ConfirmParams {
        // The message names the whole tool, so the title may be cut.
        title: cut_chars(&format!("Agent {id}: allow {tool}?"), TITLE_LIMIT),
        message,
        choices: vec![
            ConfirmChoice {
                id: DENY.to_owned(),
                label: "Deny".to_owned(),
            },
            ConfirmChoice {
                id: ALLOW.to_owned(),
                label: "Allow once".to_owned(),
            },
        ],
        cancel_id: Some(DENY.to_owned()),
    })
}

/// The ask in the chat, in one or two lines: the dialog has the whole call.
#[must_use]
pub fn question(ask: &Value) -> String {
    let field = |name: &str| ask.get(name).and_then(Value::as_str).unwrap_or_default();
    let (tool, summary) = (field("tool"), field("summary"));
    if summary.is_empty() || summary == tool {
        format!("Allow {tool}?")
    } else {
        format!("Allow {tool}?\n{summary}")
    }
}

/// How long the daemon waits for this answer.
#[must_use]
pub fn wait(ask: &Value) -> Duration {
    ask.get("timeoutSecs")
        .and_then(Value::as_u64)
        .map_or(DEFAULT_PERMISSION_TIMEOUT, Duration::from_secs)
}

/// `true` only when the user picked Allow once.
#[must_use]
pub fn allowed(result: &ConfirmResult) -> bool {
    result.choice.as_deref() == Some(ALLOW)
}

#[cfg(test)]
#[path = "confirm_tests.rs"]
mod tests;
