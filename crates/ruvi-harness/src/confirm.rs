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

/// The dialog for one `agent/confirm` ask.
#[must_use]
pub fn dialog(ask: &Value) -> ConfirmParams {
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
    lines.push(format!("Backend: {}", field("backend")));
    ConfirmParams {
        title: cut_chars(&format!("Agent {id}: allow {tool}?"), TITLE_LIMIT),
        message: cut_chars(&lines.join("\n"), MESSAGE_LIMIT),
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
