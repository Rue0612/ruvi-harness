//! What the daemon sends back to the client in the middle of a request: asks
//! (harness ADR `0004`) and notifications (harness decision `0005`).
//!
//! A client opts in per request: `agent/prompt` with `confirm: true` lets the
//! daemon send `agent/confirm` back on the same connection while the turn runs.
//! A missing answer, a late answer or a closed connection counts as a no.

use std::time::Duration;

use serde_json::Value;

/// The daemon's ask to the client when an agent wants to run a tool.
pub const AGENT_CONFIRM: &str = "agent/confirm";

/// The daemon's notification carrying a running turn's output.
pub const AGENT_OUTPUT: &str = "agent/output";

/// Tells the client which turns of a chat `turn/watch` shows (decision 0077).
pub const TURNS_KEPT: &str = "turn/kept";

/// Tells the client that the output of a kept turn follows, and its key.
pub const TURN_STARTED: &str = "turn/started";

/// Tells the client that watches a turn how it ended.
pub const TURN_ENDED: &str = "turn/ended";

/// Tells the client that the user was asked, by another client or before it
/// came. There is nothing to answer.
pub const AGENT_ASKED: &str = "agent/asked";

/// Tells the client how such a question was answered.
pub const AGENT_ANSWERED: &str = "agent/answered";

/// The other end of a connection, which the daemon may ask a question or
/// notify. `Send`, because an agent's tools ask from another thread than the
/// turn's.
pub trait PeerAsk: Send {
    /// Sends `method` with `params` and waits up to `timeout` for the answer.
    ///
    /// Returns the answer's `result`, or `None` on an error answer, a timeout
    /// or a closed connection.
    fn ask(&mut self, method: &str, params: &Value, timeout: Duration) -> Option<Value>;

    /// Whether the daemon answers `method` by itself and keeps the question
    /// for later, so that nobody waits for the user now.
    fn keeps(&self, _method: &str) -> bool {
        false
    }

    /// Sends `method` with `params`, expecting no answer. A client that is
    /// gone or stuck is dropped, so this never blocks a turn for long.
    fn notify(&mut self, method: &str, params: &Value);
}
