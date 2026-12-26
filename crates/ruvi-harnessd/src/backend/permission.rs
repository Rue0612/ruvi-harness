//! Tool permission asks from agents (harness ADR `0004`).
//!
//! An agent asks before it runs a tool it was not given up front. The backend
//! turns the protocol's own request (`driver/request_permission` or ACP
//! `session/request_permission`) into a [`PermissionRequest`] and calls the
//! caller's [`PermissionAsk`]. Every field comes from the agent, so it is
//! untrusted text for display only. Anything but [`PermissionDecision::Allow`]
//! denies, and the daemon never grants a tool for good.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How long the daemon waits for an answer before it denies the tool.
pub const DEFAULT_PERMISSION_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// One tool the agent wants to run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// Tool name, such as `Bash`.
    pub tool: String,
    /// One-line description of the call, as the agent wrote it.
    pub summary: String,
    /// The tool's input, as the agent sent it (`null` when unknown).
    #[serde(default)]
    pub input: Value,
}

/// The answer to a [`PermissionRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionDecision {
    /// Run the tool this once.
    Allow,
    /// Refuse the tool.
    Deny,
    /// Refuse the tool without asking, because its question is too long to
    /// show whole.
    TooLong,
    /// Refuse the tool for now: the user is asked, and the agent hears the
    /// answer in a later turn.
    Later,
}

/// Why a tool call is refused with [`PermissionDecision::TooLong`], for the
/// agent and the user.
pub const TOO_LONG_MESSAGE: &str = "input exceeded 1500-character limit and could not be shown \
     whole, so nobody was asked; split it into smaller calls";

/// Why a tool call is refused with [`PermissionDecision::Later`], for the
/// agent.
pub const LATER_MESSAGE: &str = "this call needs the user's yes, and they were asked; do what you \
     can without it, then end your turn: you go on when they answered";

/// Asks someone about a tool call and returns the answer.
pub type PermissionAsk<'a> = dyn FnMut(&PermissionRequest) -> PermissionDecision + 'a;

/// The answer when nobody can be asked: deny.
#[must_use]
pub fn deny_all(_request: &PermissionRequest) -> PermissionDecision {
    PermissionDecision::Deny
}

/// Marks text cut to a limit.
pub const CUT_MARKER: &str = "…";

/// `text` cut to `limit` characters, the last one being [`CUT_MARKER`].
#[must_use]
pub fn cut_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let kept: String = text
        .chars()
        .take(limit.saturating_sub(CUT_MARKER.chars().count()))
        .collect();
    kept + CUT_MARKER
}
