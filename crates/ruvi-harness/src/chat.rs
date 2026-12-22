//! `:Harness chat {id}`: a chat with a running agent in a new tab (harness
//! decision `0005`, Ruvi ADR 0022).
//!
//! The tab is rooted at the agent's worktree and shows a transcript buffer
//! the plugin owns, with an input box docked at its bottom. Each line sent
//! from the box becomes one `agent/prompt`; the turn's `agent/output`
//! notifications are written into the transcript with `editor/stream/write`
//! as they arrive. One stream per chat stays open for the tab's life, so the
//! transcript only ever grows at its end.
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
use tokio::sync::mpsc;

use crate::chat_output::{self, TurnOutput};
use crate::host::{Host, HostError};
use crate::outcome::Outcomes;
use crate::protocol::{
    InputClosedParams, InputOpenParams, InputOpenResult, InputSubmitParams, METHOD_NOT_FOUND,
    Position, StreamCloseParams, StreamOpenParams, StreamOpenResult, StreamWriteParams,
    TabOpenParams, TabOpenResult, methods,
};
use crate::review::{self, Reviews};

/// Title prefix of a chat tab.
const TAB_TITLE_PREFIX: &str = "Chat";
/// Drawn before the text in the input box.
const INPUT_PROMPT: &str = "> ";
/// Shown, dimmed, while the input box is empty.
const INPUT_PLACEHOLDER: &str = "Message the agent; <CR> sends, <C-j> adds a line";
/// Where the transcript's one stream starts: the top of the empty buffer.
const TRANSCRIPT_START: Position = Position { line: 0, col: 0 };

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
    /// Transcript text, in order, for the tab's writer task.
    transcript: mpsc::UnboundedSender<String>,
    /// A turn is running: one at a time per chat.
    busy: Arc<AtomicBool>,
}

/// The open chats, by input box.
#[derive(Clone, Default)]
pub struct Chats {
    open: Arc<Mutex<HashMap<u64, Chat>>>,
    /// Set when a turn's end opens its review (`review` module).
    reviews: Option<Reviews>,
    /// The reviews chats wait for and the reasons owed to agents.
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

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Chat>> {
        // A panic while holding the lock leaves the map usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a `ui/input/submit`: sends the text to the agent as a new turn,
    /// unless a turn of this chat still runs. Unknown inputs are ignored.
    pub fn submit(&self, host: &Host, params: Value) {
        let Ok(InputSubmitParams { input, text }) = serde_json::from_value(params) else {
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
            let _ = chat.transcript.send(chat_output::note(
                "busy",
                &format!(
                    "the agent is still on a turn; wait, or :Harness cancel {}",
                    chat.target.id
                ),
            ));
            return;
        }
        let _ = chat.transcript.send(chat_output::user_text(text));
        let feedback = self.outcomes.take_feedback(&chat.target);
        if feedback.is_some() {
            let note = "your reasons for the rejected parts go with this message";
            let _ = chat.transcript.send(chat_output::note("review", note));
        }
        let (target, out, busy, reviews, outcomes) = (
            chat.target.clone(),
            chat.transcript.clone(),
            chat.busy.clone(),
            self.reviews.clone(),
            self.outcomes.clone(),
        );
        let (host, runtime, text) = (
            host.clone(),
            tokio::runtime::Handle::current(),
            feedback.unwrap_or_default() + text,
        );
        tokio::spawn(async move {
            let diagnostics = crate::diagnostics::fetch(&host).await;
            let ended = tokio::task::spawn_blocking({
                let (target, out, host) = (target.clone(), out.clone(), host.clone());
                move || {
                    run_turn(&target, &text, diagnostics, &out, &mut |ask| {
                        crate::plugin::ask_user(&runtime, &host, ask)
                    });
                }
            })
            .await;
            if let Err(err) = ended {
                eprintln!("ruvi-harness: a chat turn failed: {err}");
            }
            if let Some(reviews) = reviews {
                let note = match review::after_turn(&host, &target, &reviews).await {
                    Ok(Some(turn)) => {
                        if let Some(review) = turn.review {
                            outcomes.wait_for(review, &target, out.clone());
                        }
                        Some(turn.text)
                    }
                    Ok(None) => None,
                    Err(err) => Some(format!("no review of this turn: {err}")),
                };
                if let Some(note) = note {
                    let _ = out.send(chat_output::note("review", &note));
                }
            }
            busy.store(false, Ordering::Release);
        });
    }

    /// Takes a `review/resolved`: tells the chat that opened the review how
    /// it ended (`outcome` module).
    pub fn resolved(&self, params: Value) {
        self.outcomes.resolved(params);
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

/// Opens the chat tab on `worktree`: transcript, docked input and the
/// transcript's stream. Returns the message to show.
pub async fn open(
    host: &Host,
    chats: &Chats,
    target: Target,
    worktree: PathBuf,
) -> Result<String, HostError> {
    let tab: TabOpenResult = host
        .request(
            methods::TAB_OPEN,
            &TabOpenParams {
                root: worktree,
                title: format!("{TAB_TITLE_PREFIX} {}", target.id),
                transcript: true,
            },
        )
        .await?;
    let buffer = tab.buffer.ok_or_else(|| HostError {
        code: METHOD_NOT_FOUND,
        message: "this Ruvi has no transcript tabs (Ruvi ADR 0022)".to_owned(),
    })?;
    let InputOpenResult { input } = host
        .request(
            methods::UI_INPUT_OPEN,
            &InputOpenParams {
                tab: tab.tab,
                prompt: INPUT_PROMPT.to_owned(),
                placeholder: INPUT_PLACEHOLDER.to_owned(),
            },
        )
        .await?;
    let StreamOpenResult { stream } = host
        .request(
            methods::EDITOR_STREAM_OPEN,
            &StreamOpenParams {
                buffer,
                at: TRANSCRIPT_START,
            },
        )
        .await?;
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(write_transcript(host.clone(), stream, rx));
    let message = format!("{}: chat opened in a new tab", target.id);
    chats.lock().insert(
        input,
        Chat {
            target,
            transcript: tx,
            busy: Arc::new(AtomicBool::new(false)),
        },
    );
    Ok(message)
}

/// Writes the chat's transcript text in order, one write at a time, until
/// the chat is gone or Ruvi refuses a write (the tab closed).
async fn write_transcript(host: Host, stream: u64, mut rx: mpsc::UnboundedReceiver<String>) {
    while let Some(text) = rx.recv().await {
        let write = StreamWriteParams { stream, text };
        if host
            .request::<_, Value>(methods::EDITOR_STREAM_WRITE, &write)
            .await
            .is_err()
        {
            return;
        }
    }
    let _ = host
        .request::<_, Value>(methods::EDITOR_STREAM_CLOSE, &StreamCloseParams { stream })
        .await;
}

/// Runs one turn: `agent/prompt` with the text and the editor's diagnostics,
/// its output streamed into `out`. Tool asks go to `confirm`. Blocks on the
/// daemon.
fn run_turn(
    target: &Target,
    text: &str,
    diagnostics: Option<Value>,
    out: &mpsc::UnboundedSender<String>,
    confirm: &mut dyn FnMut(&Value) -> bool,
) {
    let mut output = TurnOutput::new(&target.id);
    let mut params = json!({
        "repoPath": target.project_root,
        "id": target.id,
        "prompt": text,
        "confirm": true,
    });
    crate::diagnostics::attach(&mut params, diagnostics);
    let answer = DaemonClient::new(&target.socket)
        .call_streaming(
            "agent/prompt",
            &params,
            &mut |method, ask| {
                if method == AGENT_CONFIRM {
                    Ok(json!({ "allow": confirm(ask) }))
                } else {
                    Err((METHOD_NOT_FOUND, format!("unknown ask `{method}`")))
                }
            },
            &mut |method, note| {
                if method == AGENT_OUTPUT
                    && let Some(text) = output.accept(note)
                {
                    let _ = out.send(text);
                }
            },
        )
        .map_err(|err| err.to_string());
    let _ = out.send(output.end(&answer));
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
