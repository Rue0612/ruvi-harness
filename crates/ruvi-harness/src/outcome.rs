//! How a turn's review ended, back in its chat (Ruvi ADR 0031).
//!
//! Ruvi sends `review/resolved` once the user finishes or cancels a review.
//! The chat whose turn opened that review writes what the user kept into its
//! transcript, one line per file. The reasons the user gave for rejected
//! hunks go to the agent with the next message the user sends it: a
//! rejection never starts a turn by itself.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::chat::Target;
use crate::chat_output;

/// Tag of the transcript notes this module writes.
const NOTE_TAG: &str = "review";
/// Opens the rejection reasons sent ahead of the user's next message.
const FEEDBACK_HEADER: &str = "In the review of your last change, the user rejected these parts:";
/// Separates the rejection reasons from the user's own message.
const FEEDBACK_END: &str = "The user's message follows.";

/// `review/resolved` parameters, as in Ruvi's `:help plugin-api`.
#[derive(Debug, Deserialize)]
struct Resolved {
    review: u64,
    decision: String,
    #[serde(default)]
    applied: Vec<Applied>,
}

/// One file's outcome in `review/resolved`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Applied {
    #[serde(default)]
    path: Option<String>,
    accepted_hunks: usize,
    rejected_hunks: usize,
    #[serde(default)]
    rejection_reasons: Vec<Reason>,
}

/// Why the user rejected one hunk.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reason {
    base_line: usize,
    reason: String,
}

/// A review whose end a chat waits for.
struct Waiting {
    agent: (PathBuf, String),
    project_root: PathBuf,
    transcript: mpsc::UnboundedSender<String>,
}

#[derive(Default)]
struct State {
    waiting: HashMap<u64, Waiting>,
    /// Rejection reasons not yet sent, by agent.
    feedback: HashMap<(PathBuf, String), String>,
}

/// The reviews chats wait for, and the reasons waiting for each agent.
#[derive(Clone, Default)]
pub struct Outcomes(Arc<Mutex<State>>);

impl Outcomes {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the state usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that review `review`, opened by `target`'s turn, reports to
    /// `transcript` when it ends.
    pub fn wait_for(
        &self,
        review: u64,
        target: &Target,
        transcript: mpsc::UnboundedSender<String>,
    ) {
        let waiting = Waiting {
            agent: agent_key(target),
            project_root: target.project_root.clone(),
            transcript,
        };
        self.lock().waiting.insert(review, waiting);
    }

    /// Takes a `review/resolved`: writes how the review ended into its chat
    /// and keeps the rejection reasons for the agent. Other reviews are
    /// ignored.
    pub fn resolved(&self, params: Value) {
        let Ok(resolved) = serde_json::from_value::<Resolved>(params) else {
            return;
        };
        let mut state = self.lock();
        let Some(waiting) = state.waiting.remove(&resolved.review) else {
            return;
        };
        let reasons = reasons_text(&resolved, &waiting.project_root);
        let mut note = summary(&resolved, &waiting.project_root);
        if !reasons.is_empty() {
            note.push_str("\nthe reasons go to the agent with your next message");
            let pending = state.feedback.entry(waiting.agent).or_default();
            pending.push_str(&reasons);
        }
        let _ = waiting.transcript.send(chat_output::note(NOTE_TAG, &note));
    }

    /// The text to send ahead of the user's next message to `target`: the
    /// rejection reasons not sent yet, if any. Taking them clears them.
    pub fn take_feedback(&self, target: &Target) -> Option<String> {
        let reasons = self.lock().feedback.remove(&agent_key(target))?;
        Some(format!("{FEEDBACK_HEADER}\n{reasons}\n{FEEDBACK_END}\n\n"))
    }
}

fn agent_key(target: &Target) -> (PathBuf, String) {
    (target.project_root.clone(), target.id.clone())
}

/// `path` relative to `root` when inside it, else as given.
fn shown_path(path: Option<&str>, root: &Path) -> String {
    let Some(path) = path else {
        return "a file".to_owned();
    };
    Path::new(path)
        .strip_prefix(root)
        .map_or_else(|_| path.to_owned(), |p| p.display().to_string())
}

/// One line per file: what the user kept of review `resolved`.
fn summary(resolved: &Resolved, root: &Path) -> String {
    if resolved.applied.is_empty() {
        return format!("review {} closed, nothing applied", resolved.review);
    }
    let mut text = format!("review {} ended: {}", resolved.review, resolved.decision);
    for file in &resolved.applied {
        let _ = write!(
            text,
            "\n{}: {} accepted, {} rejected",
            shown_path(file.path.as_deref(), root),
            file.accepted_hunks,
            file.rejected_hunks,
        );
        for reason in &file.rejection_reasons {
            let _ = write!(text, "\n  line {}: {}", reason.base_line, reason.reason);
        }
    }
    text
}

/// The rejection reasons of `resolved`, one `- path, line N: reason` each.
fn reasons_text(resolved: &Resolved, root: &Path) -> String {
    let mut text = String::new();
    for file in &resolved.applied {
        let path = shown_path(file.path.as_deref(), root);
        for reason in &file.rejection_reasons {
            let _ = writeln!(
                text,
                "- {path}, line {}: {}",
                reason.base_line, reason.reason
            );
        }
    }
    text
}

#[cfg(test)]
#[path = "outcome_tests.rs"]
mod tests;
