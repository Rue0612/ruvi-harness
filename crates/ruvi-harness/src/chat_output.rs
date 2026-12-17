//! What the chat tab writes into its transcript (harness decision `0005`).
//!
//! Agent output is untrusted: it is written as plain text, never read as a
//! command, stripped of control characters, and bounded per chunk and per
//! turn with the daemon's own limits, so a misbehaving daemon or driver
//! cannot flood the editor either.

use ruvi_harnessd::agent_output::{CHUNK_LIMIT_BYTES, TURN_OUTPUT_LIMIT_BYTES};
use serde_json::Value;

/// Put before each line the user sent, in the transcript.
const USER_LINE_PREFIX: &str = "> ";
/// Written once a turn reaches [`TURN_OUTPUT_LIMIT_BYTES`].
const LIMIT_NOTICE: &str = "[status] live output limit reached; the rest of this turn is not shown";

/// The user's message as the transcript shows it: each line quoted, with a
/// blank line around it.
#[must_use]
pub fn user_text(text: &str) -> String {
    let quoted: Vec<String> = clean(text)
        .lines()
        .map(|line| format!("{USER_LINE_PREFIX}{line}"))
        .collect();
    format!("\n{}\n\n", quoted.join("\n"))
}

/// A line the plugin itself writes (`[busy] ...`, `[error] ...`).
#[must_use]
pub fn note(tag: &str, text: &str) -> String {
    format!("\n[{tag}] {}\n", clean(text))
}

/// Filters and bounds the `agent/output` notifications of one turn.
#[derive(Debug)]
pub struct TurnOutput {
    id: String,
    turn: Option<u64>,
    written: usize,
    limited: bool,
}

impl TurnOutput {
    /// Output of agent `id`'s next turn.
    #[must_use]
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            turn: None,
            written: 0,
            limited: false,
        }
    }

    /// Whether any output was written.
    #[must_use]
    pub fn wrote_any(&self) -> bool {
        self.written > 0
    }

    /// The transcript text for one `agent/output` notification, or `None` when
    /// it is not for this agent and turn, is malformed, or the turn is over
    /// its limit. The first turn number seen is this turn's.
    pub fn accept(&mut self, params: &Value) -> Option<String> {
        if self.limited || params["id"].as_str() != Some(self.id.as_str()) {
            return None;
        }
        let turn = params["turn"].as_u64()?;
        if *self.turn.get_or_insert(turn) != turn {
            return None;
        }
        let kind = params["kind"].as_str()?;
        let raw = params["text"].as_str()?;
        let chunk = &raw[..floor_boundary(raw, CHUNK_LIMIT_BYTES)];
        let left = TURN_OUTPUT_LIMIT_BYTES - self.written;
        let kept = &chunk[..floor_boundary(chunk, left)];
        self.limited = kept.len() < chunk.len();
        self.written += kept.len();
        let mut out = match kind {
            "text" => clean(kept),
            "tool" => note("tool", kept),
            "status" => note("status", kept),
            _ => return None,
        };
        if self.limited {
            out.push('\n');
            out.push_str(LIMIT_NOTICE);
            out.push('\n');
        }
        Some(out)
    }

    /// What closes the turn in the transcript, from the `agent/prompt`
    /// answer. The reply itself is written only when nothing streamed (a
    /// daemon that does not stream), bounded like streamed output.
    #[must_use]
    pub fn end(&self, answer: &Result<Value, String>) -> String {
        let res = match answer {
            Ok(res) => res,
            Err(err) => return note("error", err),
        };
        let mut out = String::new();
        if !self.wrote_any() {
            let text = res["text"].as_str().unwrap_or_default();
            out.push_str(&clean(
                &text[..floor_boundary(text, TURN_OUTPUT_LIMIT_BYTES)],
            ));
        }
        if res["proxyKilled"].as_bool() == Some(true) {
            out.push_str(&note(
                "warn",
                "the egress proxy cut the agent off because a secret tried to leave the sandbox",
            ));
        }
        if let Some(problem) = res["quotaProblem"].as_str() {
            out.push_str(&note("quota", problem));
        }
        let reason = res["report"]["stop_reason"].as_str().unwrap_or("done");
        out.push_str(&note("turn ended", reason));
        out
    }
}

/// `text` without control characters, except newlines and tabs: no escape
/// sequence from an agent reaches the editor.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// The longest prefix length of `text`, at most `max`, that ends on a
/// character boundary.
fn floor_boundary(text: &str, max: usize) -> usize {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
#[path = "chat_output_tests.rs"]
mod tests;
