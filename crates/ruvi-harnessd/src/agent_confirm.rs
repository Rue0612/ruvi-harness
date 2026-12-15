//! Turns an agent's tool-permission request into an `agent/confirm` ask to
//! the client, and its answer into a decision (harness ADR `0004`).
//!
//! A tool runs only on an explicit `{"allow": true}`. Plan mode, no client to
//! ask, no answer in time, an error answer or anything else is a no.

use std::time::Duration;

use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use crate::agents::AgentInfo;
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::peer::{AGENT_CONFIRM, PeerAsk};

/// Longest tool summary sent to the client, in characters.
pub const SUMMARY_LIMIT: usize = 200;
/// Longest tool input sent to the client, as compact JSON, in characters.
pub const INPUT_LIMIT: usize = 1500;
/// Marks text cut to a limit.
pub const CUT_MARKER: &str = "…";

/// What one ask needs besides the request.
pub struct ConfirmContext<'a> {
    /// The agent that asks.
    pub info: &'a AgentInfo,
    /// The turn's mode.
    pub mode: ExecutionMode,
    /// How long to wait for the answer.
    pub timeout: Duration,
}

/// Decides one request, asking `peer` when there is one.
#[must_use]
pub fn decide<'p>(
    ctx: &ConfirmContext<'_>,
    peer: Option<&mut (dyn PeerAsk + 'p)>,
    request: &PermissionRequest,
) -> PermissionDecision {
    let decision = match (ctx.mode, peer) {
        (ExecutionMode::Plan, _) | (_, None) => PermissionDecision::Deny,
        (ExecutionMode::Build, Some(peer)) => {
            let answer = peer.ask(
                AGENT_CONFIRM,
                &confirm_params(ctx.info, request),
                ctx.timeout,
            );
            if answer.as_ref().and_then(|a| a.get("allow")) == Some(&Value::Bool(true)) {
                PermissionDecision::Allow
            } else {
                PermissionDecision::Deny
            }
        }
    };
    let word = match decision {
        PermissionDecision::Allow => "allowed",
        PermissionDecision::Deny => "denied",
    };
    eprintln!(
        "ruvi-harnessd: agent `{}` asked to run `{}`: {word}",
        ctx.info.id,
        cut(&request.tool, SUMMARY_LIMIT)
    );
    decision
}

/// The `agent/confirm` params for one request.
#[must_use]
pub fn confirm_params(info: &AgentInfo, request: &PermissionRequest) -> Value {
    let input = if request.input.is_null() {
        String::new()
    } else {
        cut(&request.input.to_string(), INPUT_LIMIT)
    };
    json!({
        "id": info.id,
        "backend": info.backend,
        "tool": cut(&request.tool, SUMMARY_LIMIT),
        "summary": cut(&request.summary, SUMMARY_LIMIT),
        "input": input,
    })
}

/// `text` cut to `limit` characters, the last one being [`CUT_MARKER`].
#[must_use]
pub fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let kept: String = text
        .chars()
        .take(limit.saturating_sub(CUT_MARKER.chars().count()))
        .collect();
    kept + CUT_MARKER
}

#[cfg(test)]
#[path = "agent_confirm_tests.rs"]
mod tests;
