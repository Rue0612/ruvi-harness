//! Asks that the daemon sends back to the client in the middle of a request
//! (harness ADR `0004`).
//!
//! A client opts in per request: `agent/prompt` with `confirm: true` lets the
//! daemon send `agent/confirm` back on the same connection while the turn runs.
//! A missing answer, a late answer or a closed connection counts as a no.

use std::time::Duration;

use serde_json::Value;

/// The daemon's ask to the client when an agent wants to run a tool.
pub const AGENT_CONFIRM: &str = "agent/confirm";

/// The other end of a connection, which the daemon may ask a question.
pub trait PeerAsk {
    /// Sends `method` with `params` and waits up to `timeout` for the answer.
    ///
    /// Returns the answer's `result`, or `None` on an error answer, a timeout
    /// or a closed connection.
    fn ask(&mut self, method: &str, params: &Value, timeout: Duration) -> Option<Value>;
}
