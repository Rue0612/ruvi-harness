//! One turn of a chat: a message to the agent, the output it streams back,
//! and the review of its work (harness decision `0005`).

use std::path::PathBuf;

use crate::host::Host;
use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::peer::{AGENT_CONFIRM, AGENT_OUTPUT};
use serde_json::{Value, json};

use crate::chat::Target;
use crate::chat_feed::{Feed, Opens};
use crate::chat_marks::{Mark, Marked};
use crate::chat_output::{self, ChatOut, TurnEnd, TurnOutput};
use crate::confirm;
use crate::mode::Mode;
use crate::outcome::{Feedback, Outcomes};
use crate::protocol::{ChatBlockKind, ChatBlockRef, METHOD_NOT_FOUND};
use crate::review::{self, Reviews};

/// Follows the number of marked messages the agent does not get.
const MARKS_LEFT_OUT: &str =
    "marked message(s) did not reach the agent: too much text, or gone from the chat";
/// Separates what the harness says ahead of a message from the user's words.
const MESSAGE_FOLLOWS: &str = "The user's message follows.";

/// One message to the agent and what comes of it.
pub struct Turn {
    pub host: Host,
    pub target: Target,
    pub worktree: PathBuf,
    pub feed: Feed,
    pub text: String,
    /// Whether the agent may write.
    pub mode: Mode,
    /// How many blocks the user marked, and those the chat still has.
    pub marked: usize,
    pub marks: Vec<Mark>,
    pub feedback: Option<Feedback>,
}

/// What the agent reads: what the harness says `ahead`, then the user's
/// words.
fn prompt(ahead: &str, text: &str) -> String {
    if ahead.is_empty() {
        return text.to_owned();
    }
    format!("{ahead}{MESSAGE_FOLLOWS}\n\n{text}")
}

impl Turn {
    /// Sends the message and shows the turn. `reviews` opens the review of
    /// its work.
    pub async fn run(mut self, reviews: Option<&Reviews>, outcomes: &Outcomes) -> TurnEnd {
        let diagnostics = crate::diagnostics::fetch(&self.host).await;
        let runtime = tokio::runtime::Handle::current();
        let (host, target, feed) = (self.host.clone(), self.target.clone(), self.feed.clone());
        let output = TurnOutput::new(&self.target.id, &self.worktree);
        let feedback = self.feedback.as_ref().map(|f| f.text.as_str());
        let (feedback, text) = (feedback.unwrap_or_default().to_owned(), self.text.clone());
        let (worktree, count) = (self.worktree.clone(), self.marked);
        let mode = self.mode;
        let marks = std::mem::take(&mut self.marks);
        let ended = tokio::task::spawn_blocking(move || {
            let marked = Marked::new(&worktree, marks);
            let left_out = count - marked.messages.len();
            if left_out > 0 {
                let told = format!("{left_out} {MARKS_LEFT_OUT}");
                feed.show(chat_output::note("marked", &told));
            }
            let mut params = json!({
                "repoPath": target.project_root,
                "id": target.id,
                "prompt": prompt(&(marked.prompt() + &feedback), &text),
                "mode": mode,
                "confirm": true,
            });
            crate::diagnostics::attach(&mut params, diagnostics);
            marked.attach(&mut params);
            run_turn(&target, &params, output, &feed, &mut |ask| {
                let words = confirm::question(ask);
                let block = feed.wait(ChatBlockKind::Permission, &words, None);
                // Ruvi must have the block before the question names it.
                feed.wait_shown();
                let tab = feed.tab();
                let at = Some(ChatBlockRef { tab, block });
                let outcome = crate::plugin::ask_user(&runtime, &host, ask, at);
                feed.settle(block);
                feed.update(block, &format!("{words}\n{}", outcome.status_text()));
                outcome.is_allowed()
            })
        })
        .await;
        let end = ended.unwrap_or_else(|err| {
            eprintln!("ruvi-harness: a chat turn failed: {err}");
            TurnEnd::Failed
        });
        match end {
            TurnEnd::Finished => {
                if let Some(feedback) = &self.feedback {
                    outcomes.delivered(feedback);
                }
            }
            TurnEnd::Cancelled | TurnEnd::Failed => {}
        }
        if let Some(reviews) = reviews {
            self.review(reviews, outcomes).await;
        }
        end
    }

    /// Opens the review of the turn's work, which waits in the chat.
    async fn review(&self, reviews: &Reviews, outcomes: &Outcomes) {
        let opened = |review, note| outcomes.opened(review, &self.target, &self.feed, note);
        let note = match review::after_turn(&self.host, &self.target, reviews, opened).await {
            Ok(note) => note,
            Err(err) => Some(format!("no review of this turn: {err}")),
        };
        if let Some(note) = note {
            self.feed.show(chat_output::note("review", &note));
        }
    }
}

/// Runs one turn: `agent/prompt` with `params`, its output shown in `feed`.
/// Tool asks go to `confirm`. Blocks on the daemon.
fn run_turn(
    target: &Target,
    params: &Value,
    mut output: TurnOutput,
    feed: &Feed,
    confirm: &mut dyn FnMut(&Value) -> bool,
) -> TurnEnd {
    let answer = DaemonClient::new(&target.socket)
        .call_streaming(
            "agent/prompt",
            params,
            &mut |method, ask| {
                if method == AGENT_CONFIRM {
                    Ok(json!({ "allow": confirm(ask) }))
                } else {
                    Err((METHOD_NOT_FOUND, format!("unknown ask `{method}`")))
                }
            },
            &mut |method, note| {
                if method == AGENT_OUTPUT {
                    for shown in output.accept(note) {
                        feed.show(shown);
                    }
                }
            },
        )
        .map_err(|err| err.to_string());
    let (shown, last, end) = output.end(&answer);
    for out in shown {
        feed.show(out);
    }
    match (&end, last) {
        (TurnEnd::Failed, (kind, text)) => {
            feed.wait(kind, &text, Some(Opens::FailedTurn));
        }
        (_, (kind, text)) => feed.show(ChatOut::Block(kind, text)),
    }
    end
}
