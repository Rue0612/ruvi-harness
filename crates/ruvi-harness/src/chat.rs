//! `:Harness chat {id}`: a chat with a running agent in a new tab (harness
//! decision `0005`, Ruvi ADR 0022).
//!
//! The tab is rooted at the agent's worktree and shows a chat Ruvi draws
//! (Ruvi ADR 0032), with an input box docked at its bottom. Each line sent
//! from the box becomes one `agent/prompt`; the turn's `agent/output`
//! notifications become typed blocks (`chat/append`) and the agent's text
//! streams into its block (`chat/write`) as they arrive.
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

use crate::chat_output::{self, ChatOut, TurnOutput};
use crate::host::{Host, HostError};
use crate::protocol::{
    ChatAppendParams, ChatBlock, ChatBlockKind, ChatWriteParams, InputClosedParams,
    InputOpenParams, InputOpenResult, InputSubmitParams, METHOD_NOT_FOUND, TabOpenParams,
    TabOpenResult, methods,
};
use crate::review::{self, Reviews};

/// Title prefix of a chat tab.
const TAB_TITLE_PREFIX: &str = "Chat";
/// Drawn before the text in the input box.
const INPUT_PROMPT: &str = "> ";
/// Shown, dimmed, while the input box is empty.
const INPUT_PLACEHOLDER: &str = "Message the agent; <CR> sends, <C-j> adds a line";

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
    /// What the chat shows, in order, for the tab's writer task.
    transcript: mpsc::UnboundedSender<ChatOut>,
    /// A turn is running: one at a time per chat.
    busy: Arc<AtomicBool>,
}

/// The open chats, by input box.
#[derive(Clone, Default)]
pub struct Chats {
    open: Arc<Mutex<HashMap<u64, Chat>>>,
    /// Set when a turn's end opens its review (`review` module).
    reviews: Option<Reviews>,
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
        let (target, out, busy, reviews) = (
            chat.target.clone(),
            chat.transcript.clone(),
            chat.busy.clone(),
            self.reviews.clone(),
        );
        let (host, runtime, text) = (
            host.clone(),
            tokio::runtime::Handle::current(),
            text.to_owned(),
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
                    Ok(note) => note,
                    Err(err) => Some(format!("no review of this turn: {err}")),
                };
                if let Some(note) = note {
                    let _ = out.send(chat_output::review(&note));
                }
            }
            busy.store(false, Ordering::Release);
        });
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

/// Opens the chat tab on `worktree`, with its docked input. Returns the
/// message to show.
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
                transcript: false,
                chat: true,
            },
        )
        .await?;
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
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(write_chat(host.clone(), tab.tab, rx));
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

/// Shows the chat's blocks in order, one call at a time, until the chat is
/// gone or Ruvi refuses a call (the tab closed). The agent's text streams
/// into one block until another block comes.
async fn write_chat(host: Host, tab: u64, mut rx: mpsc::UnboundedReceiver<ChatOut>) {
    let mut next_id: u64 = 1;
    let mut streaming: Option<u64> = None;
    while let Some(out) = rx.recv().await {
        let sent = match out {
            ChatOut::Stream(text) if streaming.is_some() => {
                let block = streaming.unwrap_or_default();
                let write = ChatWriteParams { tab, block, text };
                host.request::<_, Value>(methods::CHAT_WRITE, &write).await
            }
            ChatOut::Stream(text) => {
                streaming = Some(next_id);
                append(&host, tab, &mut next_id, ChatBlockKind::Agent, text).await
            }
            ChatOut::Block(kind, text) => {
                streaming = None;
                append(&host, tab, &mut next_id, kind, text).await
            }
        };
        if sent.is_err() {
            return;
        }
    }
}

async fn append(
    host: &Host,
    tab: u64,
    next_id: &mut u64,
    kind: ChatBlockKind,
    text: String,
) -> Result<Value, HostError> {
    let id = *next_id;
    *next_id += 1;
    let blocks = vec![ChatBlock { id, kind, text }];
    host.request(methods::CHAT_APPEND, &ChatAppendParams { tab, blocks })
        .await
}

/// Runs one turn: `agent/prompt` with the text and the editor's diagnostics,
/// its output streamed into `out`. Tool asks go to `confirm`. Blocks on the
/// daemon.
fn run_turn(
    target: &Target,
    text: &str,
    diagnostics: Option<Value>,
    out: &mpsc::UnboundedSender<ChatOut>,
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
                if method == AGENT_OUTPUT {
                    for shown in output.accept(note) {
                        let _ = out.send(shown);
                    }
                }
            },
        )
        .map_err(|err| err.to_string());
    for shown in output.end(&answer) {
        let _ = out.send(shown);
    }
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
