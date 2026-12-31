//! What an agent wrote right before a call that needs the user's yes, which
//! the user reads as its reason (decision `0131`).
//!
//! Only the text between the call before and this one counts, so nothing
//! older passes for a reason. It is the agent's word: for display only.

use std::collections::VecDeque;

use crate::agent_output::floor_char_boundary;
use crate::backend::AgentEvent;
use crate::backend::permission::{CUT_MARKER, PermissionRequest};
use crate::hidden_chars::show_hidden;

/// Longest reason, in characters, once its hidden ones are visible.
pub const REASON_LIMIT: usize = 300;
/// Most bytes kept of a text to make its reason.
const READ_LIMIT: usize = 8 * REASON_LIMIT;
/// Most calls of a turn that may still be asked about.
const MOST_CALLS: usize = 64;
/// A driver may put the server's name and this before the name of a tool.
const SERVER_END: &str = "__";

/// A call that the driver showed, and what the agent wrote before it.
#[derive(Debug)]
struct Shown {
    tool: String,
    summary: String,
    reason: String,
}

/// What the agent said in its turn.
#[derive(Debug, Default)]
pub(crate) struct Said {
    /// Since its last call.
    text: String,
    /// The calls nobody asked about yet, the oldest first.
    calls: VecDeque<Shown>,
}

impl Said {
    /// Keeps what `event` has of it.
    pub(crate) fn saw(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::TextDelta { text } => {
                self.text.push_str(text);
                self.keep_end();
            }
            AgentEvent::ToolCall { tool, summary } => {
                if self.calls.len() == MOST_CALLS {
                    self.calls.pop_front();
                }
                self.calls.push_back(Shown {
                    tool: tool.clone(),
                    summary: summary.clone(),
                    reason: quote(&std::mem::take(&mut self.text)),
                });
            }
            _ => {}
        }
    }

    /// The reason of the call in `request`, empty when the agent gave none.
    /// It is for that call only.
    pub(crate) fn reason_of(&mut self, request: &PermissionRequest) -> String {
        let PermissionRequest { tool, summary, .. } = request;
        self.take(|call| call.tool == *tool && call.summary == *summary)
            .or_else(|| self.take(|call| !summary.is_empty() && call.summary == *summary))
            .unwrap_or_else(|| self.not_shown_yet())
    }

    /// The same for a call to `tool`, which the harness itself runs.
    pub(crate) fn reason_of_tool(&mut self, tool: &str) -> String {
        self.take(|call| call.tool.rsplit(SERVER_END).next() == Some(tool))
            .unwrap_or_else(|| self.not_shown_yet())
    }

    /// The reason of the newest call that `is_it`.
    fn take(&mut self, is_it: impl Fn(&Shown) -> bool) -> Option<String> {
        let at = self.calls.iter().rposition(is_it)?;
        self.calls.remove(at).map(|call| call.reason)
    }

    /// The call came before the driver showed it.
    fn not_shown_yet(&mut self) -> String {
        quote(&std::mem::take(&mut self.text))
    }

    fn keep_end(&mut self) {
        if self.text.len() > READ_LIMIT {
            let start = floor_char_boundary(&self.text, self.text.len() - READ_LIMIT);
            self.text.replace_range(..start, CUT_MARKER);
        }
    }
}

/// `text` on one line. A long one loses its start: what is nearest to the
/// call says most about it.
fn quote(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = show_hidden(&words.join(" "));
    let length = line.chars().count();
    if length <= REASON_LIMIT {
        return line;
    }
    let left_out = length + CUT_MARKER.chars().count() - REASON_LIMIT;
    CUT_MARKER
        .chars()
        .chain(line.chars().skip(left_out))
        .collect()
}

#[cfg(test)]
#[path = "agent_reason_tests.rs"]
mod tests;
