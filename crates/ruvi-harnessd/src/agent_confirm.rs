//! Turns an agent's tool-permission request into an `agent/confirm` ask to
//! the client, and its answer into a decision (harness ADR `0004`).
//!
//! A tool runs only on an explicit `{"allow": true}`. Plan mode, no client to
//! ask, no answer in time, an error answer or anything else is a no. So is a
//! request whose question would not carry all of it.

use std::time::Duration;

use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use crate::agent_activity::Activity;
use crate::agents::AgentInfo;
use crate::backend::permission::{PermissionDecision, PermissionRequest, cut_chars as cut};
use crate::hidden_chars::show_hidden;
use crate::peer::{AGENT_CONFIRM, PeerAsk};

/// Longest message Ruvi's `ui/confirm` dialog accepts, in characters.
pub const DIALOG_MESSAGE_LIMIT: usize = 2000;
/// Longest tool name and summary sent to the client, in characters.
pub const SUMMARY_LIMIT: usize = 200;
/// Longest tool input sent to the client, as compact JSON, in characters.
pub const INPUT_LIMIT: usize = 1500;
/// Longest agent backend label sent to the client, in characters.
pub const BACKEND_LIMIT: usize = 64;
/// Characters reserved for `confirm::dialog` labels and line breaks:
/// `"\n"` + `"Tool: \n"` + `"Input: \n"` + `"Agent: "`.
pub const DIALOG_LABELS_OVERHEAD: usize = 23;

const _: () = assert!(
    SUMMARY_LIMIT + SUMMARY_LIMIT + INPUT_LIMIT + BACKEND_LIMIT + DIALOG_LABELS_OVERHEAD
        <= DIALOG_MESSAGE_LIMIT,
    "maximum confirm_params payload must fit inside Ruvi's ui/confirm dialog limit"
);

/// What one ask needs besides the request.
pub struct ConfirmContext<'a> {
    /// The agent that asks.
    pub info: &'a AgentInfo,
    /// The turn's mode.
    pub mode: ExecutionMode,
    /// How long to wait for the answer.
    pub timeout: Duration,
    /// Where it shows that the agent waits for the user.
    pub activity: &'a Activity,
}

/// Decides one request, asking `peer` when there is one.
#[must_use]
pub fn decide<'p>(
    ctx: &ConfirmContext<'_>,
    peer: Option<&mut (dyn PeerAsk + 'p)>,
    request: &PermissionRequest,
) -> PermissionDecision {
    let reason = ctx.activity.reason_of(request);
    let decision = match (ctx.mode, peer) {
        (ExecutionMode::Plan, _) | (_, None) => PermissionDecision::Deny,
        (ExecutionMode::Build, Some(peer)) => {
            match confirm_params(ctx.info, request, &reason, ctx.timeout) {
                None => PermissionDecision::TooLong,
                Some(params) => {
                    let waits = !peer.keeps(AGENT_CONFIRM);
                    let _asking = waits.then(|| ctx.activity.asking(request));
                    answer(peer.ask(AGENT_CONFIRM, &params, ctx.timeout).as_ref())
                }
            }
        }
    };
    let word = match decision {
        PermissionDecision::Allow => "allowed",
        PermissionDecision::Deny => "denied",
        PermissionDecision::TooLong => "denied, too long to show",
        PermissionDecision::Later => "kept for the user",
    };
    eprintln!(
        "ruvi-harnessd: agent `{}` asked to run `{}`: {word}",
        ctx.info.id,
        cut(&request.tool, SUMMARY_LIMIT)
    );
    decision
}

/// The field of an answer that allows the call.
pub(crate) const ALLOW: &str = "allow";
/// The field of an answer that comes in a later turn.
pub(crate) const LATER: &str = "later";

/// Only an explicit yes allows.
fn answer(answer: Option<&Value>) -> PermissionDecision {
    let says = |field| answer.and_then(|a| a.get(field)) == Some(&Value::Bool(true));
    if says(ALLOW) {
        PermissionDecision::Allow
    } else if says(LATER) {
        PermissionDecision::Later
    } else {
        PermissionDecision::Deny
    }
}

/// The `agent/confirm` params for one request, with hidden characters made
/// visible. `None` when the question could not carry the whole call. Only a
/// summary next to the input is cut, because the input says it all. `reason`
/// has its own field, so nobody takes it for a part of the call.
#[must_use]
pub fn confirm_params(
    info: &AgentInfo,
    request: &PermissionRequest,
    reason: &str,
    timeout: Duration,
) -> Option<Value> {
    let input = if request.input.is_null() {
        String::new()
    } else {
        show_hidden(&request.input.to_string())
    };
    let tool = show_hidden(&request.tool);
    let summary = show_hidden(&request.summary);
    let backend = cut(&show_hidden(&info.backend), BACKEND_LIMIT);
    let fits = |text: &str, limit| text.chars().count() <= limit;
    let whole = fits(&tool, SUMMARY_LIMIT)
        && fits(&input, INPUT_LIMIT)
        && (!input.is_empty() || fits(&summary, SUMMARY_LIMIT));
    whole.then(|| {
        json!({
            "id": info.id,
            "backend": backend,
            "tool": tool,
            "summary": cut(&summary, SUMMARY_LIMIT),
            "input": input,
            "reason": reason,
            "timeoutSecs": timeout.as_secs(),
        })
    })
}

#[cfg(test)]
#[path = "agent_confirm_tests.rs"]
mod tests;
