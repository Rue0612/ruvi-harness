//! What the agent is told of the messages the user marked (Ruvi ADR 0032).
//!
//! The prompt names each one in the harness's own words and never quotes it,
//! so nothing an agent wrote reads as the user's. The texts go beside the
//! prompt, and the agent's `chat_read` tool answers from those alone.

use std::fmt::Write as _;
use std::path::Path;

use ruvi_harnessd::agent_chat_read::{MarkedMessage, TOOL_CHAT_READ};
use serde_json::{Value, json};

use crate::chat_feed::named_file;
use ruvi_plugin_sdk::protocol::ChatBlockKind;

/// The key of the marked messages in the `agent/prompt` params.
const PROMPT_KEY: &str = "marked";
/// Most text sent with one message, names included. Escaped in JSON it still
/// fits in one daemon request with the message and the diagnostics.
const MARKED_LIMIT_BYTES: usize = 1024 * 1024;
/// Longest file name put in the prompt, in characters.
const NAME_CHARS: usize = 120;
/// Characters of a file name put in the prompt, besides letters and digits.
/// The agent may have named the file, so no space: a name is never a
/// sentence.
const NAME_PUNCTUATION: &[char] = &['/', '.', '_', '-'];

/// One marked block of the chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub kind: ChatBlockKind,
    /// What the chat shows.
    pub text: String,
    /// A tool call's words, which may name a file.
    pub words: Option<String>,
    /// It is the agent's newest message.
    pub last: bool,
}

impl Mark {
    /// What the agent calls this message.
    fn name(&self, worktree: &Path) -> String {
        let name = match self.kind {
            ChatBlockKind::User => "an earlier message of the user",
            ChatBlockKind::Agent if self.last => "your last message in this chat",
            ChatBlockKind::Agent => "an earlier message of yours",
            ChatBlockKind::Tool => {
                let words = self.words.as_deref().unwrap_or_default();
                return plain_file(worktree, words).map_or_else(
                    || "a tool call of yours".to_owned(),
                    |file| format!("your tool call on `{file}`"),
                );
            }
            ChatBlockKind::TurnMeta => "how a turn of yours ended",
            ChatBlockKind::Image => "an image of this chat",
            ChatBlockKind::Review => "an open review of your work",
            ChatBlockKind::ReviewEnded => "how a review of your work ended",
            ChatBlockKind::Question => "a question you asked",
            ChatBlockKind::Permission => "a question about a tool you asked to run",
            ChatBlockKind::Task | ChatBlockKind::Subtask => "work of another agent",
            ChatBlockKind::Notice => "a note from the harness",
            ChatBlockKind::Warning => "a warning from the harness",
        };
        name.to_owned()
    }
}

/// The file of `worktree` that `words` name, if its name is plain.
fn plain_file(worktree: &Path, words: &str) -> Option<String> {
    let file = named_file(worktree, words)?;
    let root = worktree.canonicalize().ok()?;
    let name = file.strip_prefix(root).ok()?.to_str()?;
    let plain = |c: char| c.is_ascii_alphanumeric() || NAME_PUNCTUATION.contains(&c);
    (name.len() <= NAME_CHARS && name.chars().all(plain)).then(|| name.to_owned())
}

/// The marked messages that go with one message of the user.
#[derive(Debug)]
pub struct Marked {
    pub messages: Vec<MarkedMessage>,
}

impl Marked {
    /// Names `marks`, leaving out those past [`MARKED_LIMIT_BYTES`]. Reads
    /// the worktree.
    #[must_use]
    pub fn new(worktree: &Path, marks: Vec<Mark>) -> Self {
        let mut left = MARKED_LIMIT_BYTES;
        let mut messages = Vec::new();
        for mark in marks {
            let name = mark.name(worktree);
            if let Some(rest) = left.checked_sub(name.len() + mark.text.len()) {
                left = rest;
                messages.push(MarkedMessage {
                    name,
                    text: mark.text,
                });
            }
        }
        Self { messages }
    }

    /// What goes ahead of the user's words: the names, by number.
    #[must_use]
    pub fn prompt(&self) -> String {
        if self.messages.is_empty() {
            return String::new();
        }
        let mut text = format!(
            "The user replies to these messages of your chat; {TOOL_CHAT_READ} shows one by its number:\n"
        );
        for (at, message) in self.messages.iter().enumerate() {
            let _ = writeln!(text, "{}. {}", at + 1, message.name);
        }
        text.push('\n');
        text
    }

    /// Adds the messages to the `agent/prompt` params, when there are any.
    pub fn attach(&self, params: &mut Value) {
        if !self.messages.is_empty() {
            params[PROMPT_KEY] = json!(self.messages);
        }
    }
}

#[cfg(test)]
#[path = "chat_marks_tests.rs"]
mod tests;
