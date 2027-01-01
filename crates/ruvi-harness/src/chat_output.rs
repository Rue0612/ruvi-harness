//! What the chat tab shows (harness decision `0005`, Ruvi ADR 0032): typed
//! blocks Ruvi draws, and the agent's text streamed into its own block.
//!
//! Agent output is untrusted: it is written as plain text, never read as a
//! command, stripped of control characters, and bounded per chunk and per
//! turn with the daemon's own limits, so a misbehaving daemon or driver
//! cannot flood the editor either.

use std::path::Path;

use ruvi_harnessd::agent_output::{
    CHUNK_LIMIT_BYTES, TURN_OUTPUT_LIMIT_BYTES, floor_char_boundary,
};
use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::project_chat::opened::{OPENED_OUTPUT, WOKE_OUTPUT};
use ruvi_harnessd::project_chat::{PROJECT_CHAT, TITLE};
use ruvi_harnessd::spend_format::{TurnSpendSummary, format_turn_spend};
use serde::Deserialize;
use serde_json::Value;

use crate::chat::one_line;
use ruvi_plugin_sdk::protocol::ChatBlockKind;

/// Longest name and task of an agent that a turn opened, in characters.
const LINE_CHARS: usize = 200;
/// Shown once a turn reaches [`TURN_OUTPUT_LIMIT_BYTES`].
const LIMIT_NOTICE: &str = "live output limit reached; the rest of this turn is not shown";

/// Stop reasons of a turn that ended as it should: the chat says only that
/// it ended. Any other reason is shown.
const NORMAL_STOPS: &[&str] = &["done", "end_turn", "completed"];
/// Stop reason of a turn the user cancelled.
const CANCELLED_STOP: &str = "cancelled";

/// A tool line without its name said twice (drivers write `Edit: Edit
/// src/lib.rs`), and with paths from the `worktree`.
pub fn tool(line: &str, worktree: &str) -> ChatOut {
    let line = clean(line).replace(worktree, "");
    let (name, rest) = line.split_once(": ").unwrap_or(("", &line));
    let twice = rest
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix(' '));
    ChatOut::Tool {
        names: twice.unwrap_or(rest).to_owned(),
        text: if twice.is_some() {
            rest.to_owned()
        } else {
            line.clone()
        },
    }
}
/// How the daemon names the limits in a message that one can raise.
const LIMITS_NAME: &str = "spending limits";

/// What the user calls the agent `id`: its id, but for the project's chat.
pub(crate) fn name(id: &str) -> &str {
    if id == PROJECT_CHAT { TITLE } else { id }
}

/// How a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    /// The agent answered.
    Finished,
    /// The user stopped it.
    Cancelled,
    /// An error or a limit stopped it.
    Failed,
}

/// One thing the chat shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatOut {
    /// A new block.
    Block(ChatBlockKind, String),
    /// The user's message about the goal with this name.
    About { goal: String, text: String },
    /// A tool call: its line, and the words that may name a file.
    Tool { text: String, names: String },
    /// More of the agent's text, at the end of its open block (a new one
    /// when the last block is not the agent's text).
    Stream(String),
    /// An agent that the turn opened, by its id, and what it does.
    Opened { agent: String, task: String },
}

/// The user's message.
#[must_use]
pub fn user_text(text: &str) -> ChatOut {
    ChatOut::Block(ChatBlockKind::User, clean(text))
}

/// A note the plugin itself shows (`busy: ...`, `error: ...`).
#[must_use]
pub fn note(tag: &str, text: &str) -> ChatOut {
    ChatOut::Block(ChatBlockKind::Notice, format!("{tag}: {}", clean(text)))
}

/// The agent that an `agent/output` of kind [`OPENED_OUTPUT`] names.
fn opened(text: &str) -> Option<ChatOut> {
    let one: Value = serde_json::from_str(text).ok()?;
    let line = |key: &str| Some(cut_chars(&one_line(one[key].as_str()?), LINE_CHARS));
    Some(ChatOut::Opened {
        agent: line("id")?,
        task: line("title")?,
    })
}

/// Filters and bounds the `agent/output` notifications of one turn.
#[derive(Debug)]
pub struct TurnOutput {
    id: String,
    /// The agent's worktree, with the `/` after it.
    worktree: String,
    turn: Option<u64>,
    written: usize,
    limited: bool,
    /// The key that opens the spending limits; empty when there is none.
    limit_key: String,
}

impl TurnOutput {
    /// Output of the next turn of agent `id`, which works in `worktree`.
    #[must_use]
    pub fn new(id: &str, worktree: &Path) -> Self {
        Self {
            id: id.to_owned(),
            worktree: format!("{}/", worktree.display()),
            turn: None,
            written: 0,
            limited: false,
            limit_key: String::new(),
        }
    }

    /// Has a warning or refusal about a limit name the key that raises it.
    #[must_use]
    pub fn naming(mut self, limit_key: &str) -> Self {
        limit_key.clone_into(&mut self.limit_key);
        self
    }

    /// Names that key under the warning at `at`, or after the refusal there.
    fn add_hint(&self, out: &mut Vec<ChatOut>, at: usize) {
        match (self.raise_hint(), &mut out[at]) {
            (Some(ChatOut::Block(_, hint)), ChatOut::Block(ChatBlockKind::Warning, text)) => {
                text.push('\n');
                text.push_str(&hint);
            }
            (Some(hint), _) => out.insert(at + 1, hint),
            (None, _) => {}
        }
    }

    /// The line that names that key.
    fn raise_hint(&self) -> Option<ChatOut> {
        let key = &self.limit_key;
        let text = format!("{key} raises the limit.");
        (!key.is_empty()).then_some(ChatOut::Block(ChatBlockKind::Warning, text))
    }

    /// Whether any output was written.
    #[must_use]
    pub fn wrote_any(&self) -> bool {
        self.written > 0
    }

    /// What one `agent/output` notification shows, or nothing when it is
    /// not for this agent and turn, is malformed, or the turn is over its
    /// limit. The first turn number seen is this turn's.
    pub fn accept(&mut self, params: &Value) -> Vec<ChatOut> {
        self.accept_one(params).unwrap_or_default()
    }

    fn accept_one(&mut self, params: &Value) -> Option<Vec<ChatOut>> {
        if params["id"].as_str() != Some(self.id.as_str()) {
            return None;
        }
        let turn = params["turn"].as_u64()?;
        if *self.turn.get_or_insert(turn) != turn {
            return None;
        }
        let kind = params["kind"].as_str()?;
        let raw = params["text"].as_str()?;
        if kind == OPENED_OUTPUT {
            // Few and short, and the chat has to show each.
            return Some(vec![opened(raw)?]);
        }
        if kind == WOKE_OUTPUT {
            let why = cut_chars(&one_line(raw), LINE_CHARS);
            return Some(vec![ChatOut::Block(ChatBlockKind::Notice, why)]);
        }
        if self.limited {
            return None;
        }
        let chunk = &raw[..floor_char_boundary(raw, CHUNK_LIMIT_BYTES)];
        let left = TURN_OUTPUT_LIMIT_BYTES - self.written;
        let kept = &chunk[..floor_char_boundary(chunk, left)];
        self.limited = kept.len() < chunk.len();
        self.written += kept.len();
        let mut out = vec![match kind {
            "text" => ChatOut::Stream(clean(kept)),
            "tool" => tool(kept, &self.worktree),
            "status" => note("status", kept),
            _ => return None,
        }];
        if self.limited {
            out.push(note("status", LIMIT_NOTICE));
        }
        Some(out)
    }

    /// What closes the turn, from the `agent/prompt` answer: what to show,
    /// then the turn's last block, and how it ended. The reply itself is
    /// shown only when nothing streamed (a daemon that does not stream),
    /// bounded like streamed output.
    #[must_use]
    pub fn end(
        &self,
        answer: &Result<Value, String>,
    ) -> (Vec<ChatOut>, (ChatBlockKind, String), TurnEnd) {
        let res = match answer {
            Ok(res) => res,
            Err(err) => {
                let last = (ChatBlockKind::Notice, format!("error: {}", clean(err)));
                let hint = self.raise_hint().filter(|_| err.contains(LIMITS_NAME));
                return (hint.into_iter().collect(), last, TurnEnd::Failed);
            }
        };
        let mut out = Vec::new();
        if !self.wrote_any() {
            let text = res["text"].as_str().unwrap_or_default();
            let text = clean(&text[..floor_char_boundary(text, TURN_OUTPUT_LIMIT_BYTES)]);
            if !text.is_empty() {
                out.push(ChatOut::Stream(text));
            }
        }
        let proxy_killed = res["proxyKilled"].as_bool() == Some(true);
        if proxy_killed {
            out.push(note(
                "warn",
                "the egress proxy cut the agent off because a secret tried to leave the sandbox",
            ));
        }
        if let Some(problem) = res["quotaProblem"].as_str() {
            out.push(note("quota", problem));
        }
        if let Some(warnings) = res["quotaWarnings"].as_array() {
            for warning in warnings.iter().filter_map(Value::as_str) {
                out.push(ChatOut::Block(ChatBlockKind::Warning, clean(warning)));
            }
        }
        let limited = |out: &ChatOut| match out {
            ChatOut::Block(ChatBlockKind::Warning, _) => true,
            ChatOut::Block(ChatBlockKind::Notice, text) => text.contains(LIMITS_NAME),
            _ => false,
        };
        if let Some(at) = out.iter().rposition(limited) {
            self.add_hint(&mut out, at);
        }
        let reason = res["report"]["stop_reason"]
            .as_str()
            .unwrap_or(NORMAL_STOPS[0]);
        let normal = NORMAL_STOPS.contains(&reason);
        let spend = turn_spend(&res["turnUsage"]);
        let base = if normal {
            format!("{} · turn ended", name(&self.id))
        } else {
            format!("{} · turn ended: {}", name(&self.id), clean(reason))
        };
        let text = match spend {
            Some(spend) => format!("{base} · {spend}"),
            None => base,
        };
        let end = match reason {
            CANCELLED_STOP => TurnEnd::Cancelled,
            _ if normal && !proxy_killed => TurnEnd::Finished,
            _ => TurnEnd::Failed,
        };
        (out, (ChatBlockKind::TurnMeta, text), end)
    }
}

/// What a `turnUsage` says was spent, when it says something.
pub fn turn_spend(usage: &Value) -> Option<String> {
    format_turn_spend(&TurnSpendSummary::deserialize(usage).ok()?)
}

/// `text` without control characters, except newlines and tabs: no escape
/// sequence from an agent reaches the editor.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

#[cfg(test)]
#[path = "chat_output_tests.rs"]
mod tests;
