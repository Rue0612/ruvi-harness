//! Turns an agent's tool-permission request into an `agent/confirm` ask to
//! the client, and its answer into a decision (harness ADR `0004`).
//!
//! A tool runs only on an explicit `{"allow": true}`. Plan mode, no client to
//! ask, no answer in time, an error answer or anything else is a no. So is a
//! request whose question would not carry all of it.

use std::time::Duration;

use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use crate::agents::AgentInfo;
use crate::backend::permission::{PermissionDecision, PermissionRequest, cut_chars as cut};
use crate::hidden_chars::show_hidden;
use crate::peer::{AGENT_CONFIRM, PeerAsk};

/// Longest tool name and summary sent to the client, in characters.
pub const SUMMARY_LIMIT: usize = 200;
/// Longest tool input sent to the client, as compact JSON, in characters.
pub const INPUT_LIMIT: usize = 1500;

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
            match confirm_params(ctx.info, request, ctx.timeout) {
                None => PermissionDecision::TooLong,
                Some(params) => answer(peer.ask(AGENT_CONFIRM, &params, ctx.timeout).as_ref()),
            }
        }
    };
    let word = match decision {
        PermissionDecision::Allow => "allowed",
        PermissionDecision::Deny => "denied",
        PermissionDecision::TooLong => "denied, too long to show",
    };
    eprintln!(
        "ruvi-harnessd: agent `{}` asked to run `{}`: {word}",
        ctx.info.id,
        cut(&request.tool, SUMMARY_LIMIT)
    );
    decision
}

/// Only an explicit yes allows.
fn answer(answer: Option<&Value>) -> PermissionDecision {
    if answer.and_then(|a| a.get("allow")) == Some(&Value::Bool(true)) {
        PermissionDecision::Allow
    } else {
        PermissionDecision::Deny
    }
}

/// The `agent/confirm` params for one request, with hidden characters made
/// visible. `None` when the question could not carry the whole call. Only a
/// summary next to the input is cut, because the input says it all.
#[must_use]
pub fn confirm_params(
    info: &AgentInfo,
    request: &PermissionRequest,
    timeout: Duration,
) -> Option<Value> {
    let input = if request.input.is_null() {
        String::new()
    } else {
        show_hidden(&request.input.to_string())
    };
    let tool = show_hidden(&request.tool);
    let summary = show_hidden(&request.summary);
    let fits = |text: &str, limit| text.chars().count() <= limit;
    let whole = fits(&tool, SUMMARY_LIMIT)
        && fits(&input, INPUT_LIMIT)
        && (!input.is_empty() || fits(&summary, SUMMARY_LIMIT));
    whole.then(|| {
        json!({
            "id": info.id,
            "backend": info.backend,
            "tool": tool,
            "summary": cut(&summary, SUMMARY_LIMIT),
            "input": input,
            "timeoutSecs": timeout.as_secs(),
        })
    })
}

#[cfg(test)]
#[path = "agent_confirm_tests.rs"]
mod tests;
