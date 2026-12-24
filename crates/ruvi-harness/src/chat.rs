//! `:Harness chat {id}`: a chat with a running agent in a new tab (harness
//! decision `0005`, Ruvi ADR 0022).
//!
//! The tab is rooted at the agent's worktree and shows a chat Ruvi draws
//! (Ruvi ADR 0032), with an input box docked at its bottom. Each line sent
//! from the box becomes one `agent/prompt`; the turn's `agent/output`
//! notifications become typed blocks and the agent's text streams into its
//! block as they arrive (`chat_feed` module).
//!
//! What needs the user waits in the chat until it is done with: a tool's
//! question, a review, reject reasons not sent yet (`outcome` module) and a
//! turn that failed.
//!
//! Closing the tab while a turn runs **cancels** the turn (`agent/cancel`):
//! an agent must not keep working where nobody can see it. The agent itself
//! keeps running; `:Harness chat` opens a new tab on it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::peer::{AGENT_CONFIRM, AGENT_OUTPUT};
use ruvi_harnessd::worktrees::{AgentWorktree, WorktreeError};
use serde_json::{Value, json};

use crate::chat_feed::{Feed, Opens, named_file};
use crate::chat_marks::{Mark, Marked};
use crate::chat_output::{self, ChatOut, TurnEnd, TurnOutput};
use crate::confirm;
use crate::host::{Host, HostError};
use crate::outcome::{Feedback, Outcomes};
use crate::protocol::{
    ChatBlockKind, ChatOpenParams, InputClosedParams, InputOpenParams, InputOpenResult,
    InputSubmitParams, Level, METHOD_NOT_FOUND, TabOpenParams, TabOpenResult, methods,
};
use crate::review::{self, Reviews};

/// Title prefix of a chat tab.
const TAB_TITLE_PREFIX: &str = "Chat";
/// Drawn before the text in the input box.
const INPUT_PROMPT: &str = "> ";
/// Shown, dimmed, while the input box is empty.
const INPUT_PLACEHOLDER: &str = "Message the agent; <CR> sends, <C-j> adds a line";
/// Told when the user opens reasons that were not sent yet.
const REASONS_HINT: &str = "these reasons go to the agent with your next message";
/// Told when the user opens a review that is over.
const REVIEW_OVER: &str = "this review is over";
/// Follows the number of marked messages the agent does not get.
const MARKS_LEFT_OUT: &str =
    "marked message(s) did not reach the agent: too much text, or gone from the chat";
/// Separates what the harness says ahead of a message from the user's words.
const MESSAGE_FOLLOWS: &str = "The user's message follows.";
/// Why no chat opens in a Ruvi without the chat view.
const OLD_RUVI: &str = "this Ruvi has no chat view (Ruvi decision 0032); update it";

/// Where a chat's daemon calls go.
#[derive(Clone, Debug)]
pub struct Target {
    /// The running agent's id.
    pub id: String,
    /// The project the agent works on.
    pub project_root: PathBuf,
    /// `daemon.sock`.
    pub socket: PathBuf,
}

/// One open chat tab.
struct Chat {
    target: Target,
    /// Where the agent works, and the tab's root.
    worktree: PathBuf,
    feed: Feed,
    /// A turn is running: one at a time per chat.
    busy: Arc<AtomicBool>,
}

/// The open chats, by input box.
#[derive(Clone, Default)]
pub struct Chats {
    open: Arc<Mutex<HashMap<u64, Chat>>>,
    /// Set when a turn's end opens its review (`review` module).
    reviews: Option<Reviews>,
    /// The reviews that wait for the user, and the reasons owed to agents.
    outcomes: Outcomes,
}

impl Chats {
    /// Chats whose turns end in a review when the daemon's write policy is
    /// `review`.
    pub fn reviewing() -> Self {
        Self {
            reviews: Some(Reviews::default()),
            ..Self::default()
        }
    }

    /// Takes a `ui/flow/action` of a review's walkthrough.
    pub fn flow_action(&self, host: &Host, params: &Value) {
        if let Some(reviews) = &self.reviews {
            reviews.mutations.action(host, params);
        }
    }

    /// Takes a `ui/flow/closed`.
    pub fn flow_closed(&self, params: &Value) {
        if let Some(reviews) = &self.reviews {
            reviews.mutations.closed(params);
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Chat>> {
        // A panic while holding the lock leaves the map usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a `review/resolved`.
    pub fn review_resolved(&self, params: Value) {
        self.outcomes.resolved(params);
    }

    /// Takes a `ui/input/submit`: sends the text to the agent as a new turn,
    /// unless a turn of this chat still runs. Unknown inputs are ignored.
    pub fn submit(&self, host: &Host, params: Value) {
        let Ok(InputSubmitParams {
            input,
            text,
            marked,
        }) = serde_json::from_value(params)
        else {
            return;
        };
        let text = text.trim();
        let chats = self.lock();
        let Some(chat) = chats.get(&input) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        if chat.busy.swap(true, Ordering::AcqRel) {
            chat.feed.show(chat_output::note(
                "busy",
                &format!(
                    "the agent is still on a turn; wait, or :Harness cancel {}",
                    chat.target.id
                ),
            ));
            return;
        }
        chat.feed.settle_failed_turns();
        let marks = chat.feed.marked(&marked);
        chat.feed.show(chat_output::user_text(text));
        let turn = Turn {
            host: host.clone(),
            target: chat.target.clone(),
            worktree: chat.worktree.clone(),
            feed: chat.feed.clone(),
            text: text.to_owned(),
            marked: marked.len(),
            marks,
            feedback: self.outcomes.feedback(&chat.target),
        };
        let (busy, chats) = (chat.busy.clone(), self.clone());
        tokio::spawn(async move {
            turn.run(&chats).await;
            busy.store(false, Ordering::Release);
        });
    }

    /// Takes a `chat/open`: shows what the block stands for.
    pub fn opened(&self, host: &Host, params: Value) {
        let Ok(ChatOpenParams { tab, block }) = serde_json::from_value(params) else {
            return;
        };
        let chats = self.lock();
        let Some(chat) = chats.values().find(|chat| chat.feed.tab() == tab) else {
            return;
        };
        let Some(opens) = chat.feed.opens(block) else {
            return;
        };
        let (host, worktree) = (host.clone(), chat.worktree.clone());
        match opens {
            Opens::FailedTurn => chat.feed.settle(block),
            Opens::Reasons => {
                tokio::spawn(async move { tell(&host, REASONS_HINT).await });
            }
            Opens::Review(review) => {
                tokio::spawn(async move {
                    let focus = json!({ "review": review });
                    let shown = host.request::<_, Value>(methods::REVIEW_FOCUS, &focus);
                    if shown.await.is_err() {
                        tell(&host, REVIEW_OVER).await;
                    }
                });
            }
            Opens::File(words) => {
                tokio::spawn(async move { open_file(&host, &worktree, &words).await });
            }
        }
    }

    /// Takes a `ui/input/closed`: the tab is gone. A running turn is
    /// cancelled, since nobody can watch it any more.
    pub fn closed(&self, params: Value) {
        let Ok(InputClosedParams { input }) = serde_json::from_value(params) else {
            return;
        };
        let Some(chat) = self.lock().remove(&input) else {
            return;
        };
        if chat.busy.load(Ordering::Acquire) {
            let target = chat.target;
            tokio::task::spawn_blocking(move || {
                if let Err(err) = DaemonClient::new(&target.socket).call(
                    "agent/cancel",
                    &json!({ "repoPath": target.project_root, "id": target.id }),
                ) {
                    eprintln!("ruvi-harness: cannot cancel {}'s turn: {err}", target.id);
                }
            });
        }
    }
}

/// The worktree of running agent `id`, or why there is no chat with it.
/// Blocks on the daemon.
pub fn locate(target: &Target) -> Result<PathBuf, String> {
    let client = DaemonClient::new(&target.socket);
    let call = |method: &str, params: &Value| {
        client
            .call(method, params)
            .map_err(|err| format!("{}: {err}", target.id))
    };
    let res = call(
        "worktree/get",
        &json!({ "repoPath": target.project_root, "id": target.id }),
    )?;
    let w: AgentWorktree =
        serde_json::from_value(res["worktree"].clone()).map_err(|err| err.to_string())?;
    if w.missing {
        return Err(WorktreeError::Gone(w.id).to_string());
    }
    let running = call("agent/list", &Value::Null)?;
    if is_running(&running, &target.id, &w.path) {
        Ok(w.path)
    } else {
        Err(format!(
            "{}: not running; start an agent with :Harness start",
            target.id
        ))
    }
}

/// Whether `agent/list` shows agent `id` working in `worktree`: the same id
/// in another repository is another agent.
#[must_use]
pub fn is_running(list: &Value, id: &str, worktree: &Path) -> bool {
    list["agents"].as_array().is_some_and(|agents| {
        agents.iter().any(|a| {
            a["id"].as_str() == Some(id) && a["worktree"].as_str().map(Path::new) == Some(worktree)
        })
    })
}

/// One message to the agent and what comes of it.
struct Turn {
    host: Host,
    target: Target,
    worktree: PathBuf,
    feed: Feed,
    text: String,
    /// How many blocks the user marked, and those the chat still has.
    marked: usize,
    marks: Vec<Mark>,
    feedback: Option<Feedback>,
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
    async fn run(mut self, chats: &Chats) {
        let diagnostics = crate::diagnostics::fetch(&self.host).await;
        let runtime = tokio::runtime::Handle::current();
        let (host, target, feed) = (self.host.clone(), self.target.clone(), self.feed.clone());
        let output = TurnOutput::new(&self.target.id, &self.worktree);
        let feedback = self.feedback.as_ref().map(|f| f.text.as_str());
        let (feedback, text) = (feedback.unwrap_or_default().to_owned(), self.text.clone());
        let (worktree, count) = (self.worktree.clone(), self.marked);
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
                "confirm": true,
            });
            crate::diagnostics::attach(&mut params, diagnostics);
            marked.attach(&mut params);
            run_turn(&target, &params, output, &feed, &mut |ask| {
                let words = confirm::question(ask);
                let block = feed.wait(ChatBlockKind::Permission, &words, None);
                let allowed = crate::plugin::ask_user(&runtime, &host, ask);
                let answer = if allowed {
                    "allowed once"
                } else {
                    "not allowed"
                };
                feed.settle(block);
                feed.update(block, &format!("{words}\n{answer}"));
                allowed
            })
        })
        .await;
        match ended {
            Ok(TurnEnd::Finished) => {
                if let Some(feedback) = &self.feedback {
                    chats.outcomes.delivered(feedback);
                }
            }
            Ok(TurnEnd::Cancelled | TurnEnd::Failed) => {}
            Err(err) => eprintln!("ruvi-harness: a chat turn failed: {err}"),
        }
        if let Some(reviews) = &chats.reviews {
            self.review(reviews, &chats.outcomes).await;
        }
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

async fn tell(host: &Host, message: &str) {
    crate::plugin::show(host, true, Level::Info, message.to_owned()).await;
}

/// Opens the file a tool call names, in a tab. Most calls name none, and
/// opening those does nothing.
async fn open_file(host: &Host, worktree: &Path, words: &str) {
    let Some(path) = named_file(worktree, words) else {
        return;
    };
    let params = json!({ "path": path, "target": "tab" });
    if let Err(err) = host
        .request::<_, Value>(methods::EDITOR_OPEN, &params)
        .await
    {
        tell(host, &format!("cannot open the file: {}", err.message)).await;
    }
}

/// Opens the chat tab on `worktree`, with its docked input. Returns the
/// message to show.
pub async fn open(
    host: &Host,
    chats: &Chats,
    target: Target,
    worktree: PathBuf,
) -> Result<String, HostError> {
    let TabOpenResult { tab } = host
        .request(
            methods::TAB_OPEN,
            &TabOpenParams {
                root: worktree.clone(),
                title: format!("{TAB_TITLE_PREFIX} {}", target.id),
                chat: true,
            },
        )
        .await?;
    let InputOpenResult { input } = host
        .request(
            methods::UI_INPUT_OPEN,
            &InputOpenParams {
                tab,
                prompt: INPUT_PROMPT.to_owned(),
                placeholder: INPUT_PLACEHOLDER.to_owned(),
            },
        )
        .await?;
    // An older Ruvi ignores `chat: true` and opens a plain tab.
    let nothing = json!({ "tab": tab, "blocks": [] });
    host.request::<_, Value>(methods::CHAT_PENDING, &nothing)
        .await
        .map_err(|err| match err.code {
            METHOD_NOT_FOUND => HostError {
                message: OLD_RUVI.to_owned(),
                ..err
            },
            _ => err,
        })?;
    let message = format!("{}: chat opened in a new tab", target.id);
    let feed = Feed::new(host.clone(), tab);
    chats.outcomes.reopened(&target, &feed);
    let chat = Chat {
        target,
        worktree,
        feed,
        busy: Arc::default(),
    };
    chats.lock().insert(input, chat);
    Ok(message)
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

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
