//! The choice dialog for an agent's tool-permission ask (`agent/confirm`,
//! harness ADR `0004`): Deny or Allow once, never "always". A chat asks in
//! its own block instead (harness ADR `0026`).

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use ruvi_harnessd::agent_confirm::DIALOG_MESSAGE_LIMIT;
use ruvi_harnessd::backend::permission::{DEFAULT_PERMISSION_TIMEOUT, TOO_LONG_MESSAGE, cut_chars};
use ruvi_plugin_sdk::protocol::{
    ChatBlockRef, ConfirmChoice, ConfirmKind, UiConfirmParams, UiConfirmResult, methods,
};
use serde_json::Value;

use crate::chat_questions::{Listed, Questions};
use crate::outcome::Agent;
use ruvi_plugin_sdk::tokio::host::Host;

/// Choice id that lets the tool run once.
pub const ALLOW: &str = "allow";
/// Choice id that refuses the tool; also what closing the dialog picks.
pub const DENY: &str = "deny";
/// Longest title Ruvi's dialog takes, in characters.
pub(crate) const TITLE_LIMIT: usize = 80;
/// Longest message Ruvi's dialog takes, in characters.
const MESSAGE_LIMIT: usize = DIALOG_MESSAGE_LIMIT;
/// How often a question that may go stale is checked.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// Structured result of asking the user whether an agent may run a tool
/// (harness ADRs `0004` and `0019`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AskOutcome {
    /// The user explicitly chose "Allow once".
    Allowed,
    /// The user denied or cancelled the dialog.
    Denied,
    /// The dialog timed out before the user answered.
    TimedOut {
        /// Timeout duration in seconds.
        timeout_secs: u64,
    },
    /// The formatted dialog exceeded [`MESSAGE_LIMIT`], so nobody was asked.
    TooLong,
    /// Reaching Ruvi's UI host failed.
    RpcError(String),
}

/// An answer on its way to who waits for it.
pub(crate) enum Heard {
    /// Of the question that Ruvi shows.
    Shown(Result<UiConfirmResult, String>),
    /// A yes or a no that the user gave in another window.
    Elsewhere(bool),
}

/// The chat that asks.
pub(crate) struct InChat<'a> {
    /// The question's block.
    pub at: ChatBlockRef,
    pub agent: Agent,
    /// Where the question can be answered too, while it waits.
    pub questions: &'a Questions,
}

impl AskOutcome {
    /// Fail-closed (ADR `0004`): only an explicit [`Self::Allowed`] permits
    /// the tool to run.
    #[must_use]
    pub(crate) const fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed)
    }

    /// Human-readable status line rendered in `ChatBlockKind::Permission`.
    #[must_use]
    pub(crate) fn status_text(&self) -> String {
        match self {
            Self::Allowed => "allowed once".to_owned(),
            Self::Denied => "denied by user".to_owned(),
            Self::TimedOut { timeout_secs } => format!("timed out after {timeout_secs}s"),
            Self::TooLong => format!("refused: {TOO_LONG_MESSAGE}"),
            Self::RpcError(err) => format!("failed: {err}"),
        }
    }
}

/// The dialog for one `agent/confirm` ask; `None` when Ruvi's dialog cannot
/// take all of it, which is a no.
#[must_use]
pub fn dialog(ask: &Value) -> Option<UiConfirmParams> {
    let field = |name: &str| ask.get(name).and_then(Value::as_str).unwrap_or_default();
    let (id, tool) = (field("id"), field("tool"));
    let mut lines = Vec::new();
    if !field("summary").is_empty() {
        lines.push(field("summary").to_owned());
    }
    lines.push(format!("Tool: {tool}"));
    if !field("input").is_empty() {
        lines.push(format!("Input: {}", field("input")));
    }
    lines.push(format!("Agent: {}", field("backend")));
    let message = lines.join("\n");
    if message.chars().count() > MESSAGE_LIMIT {
        return None;
    }
    Some(UiConfirmParams {
        // The message names the whole tool, so the title may be cut.
        title: cut_chars(&format!("Agent {id}: allow {tool}?"), TITLE_LIMIT),
        message,
        choices: vec![
            ConfirmChoice {
                id: DENY.to_owned(),
                label: "Deny".to_owned(),
                shortcut: Some('d'),
            },
            ConfirmChoice {
                id: ALLOW.to_owned(),
                label: "Allow once".to_owned(),
                // No letter: the dialog opens over whatever you are typing,
                // and one stray key must not run a tool.
                shortcut: None,
            },
        ],
        kind: ConfirmKind::Caution,
        cancel_id: Some(DENY.to_owned()),
        default_id: None,
        // Once: there is no "always" to approve.
        approve_id: Some(ALLOW.to_owned()),
        chat: None,
    })
}

/// The same ask in block `at` of the agent's chat, which already says whose
/// it is; `None` when the dialog could not take it either.
#[must_use]
pub fn card(ask: &Value, at: ChatBlockRef) -> Option<UiConfirmParams> {
    let params = dialog(ask)?;
    let field = |name: &str| ask.get(name).and_then(Value::as_str).unwrap_or_default();
    let tool = field("tool");
    let whole = format!("Allow {tool}?");
    let title = cut_chars(&whole, TITLE_LIMIT);
    let mut lines = Vec::new();
    if title != whole {
        lines.push(format!("Tool: {tool}"));
    }
    if !field("summary").is_empty() && field("summary") != tool {
        lines.push(field("summary").to_owned());
    }
    if !field("input").is_empty() {
        lines.push(format!("Input: {}", field("input")));
    }
    Some(UiConfirmParams {
        title,
        message: lines.join("\n"),
        chat: Some(at),
        ..params
    })
}

/// The ask in the chat, in one or two lines: the dialog has the whole call.
#[must_use]
pub fn question(ask: &Value) -> String {
    let field = |name: &str| ask.get(name).and_then(Value::as_str).unwrap_or_default();
    let (tool, summary) = (field("tool"), field("summary"));
    if summary.is_empty() || summary == tool {
        format!("Allow {tool}?")
    } else {
        format!("Allow {tool}?\n{summary}")
    }
}

/// How long the daemon waits for this answer.
#[must_use]
pub fn wait(ask: &Value) -> Duration {
    ask.get("timeoutSecs")
        .and_then(Value::as_u64)
        .map_or(DEFAULT_PERMISSION_TIMEOUT, Duration::from_secs)
}

/// `true` only when the user picked Allow once.
#[must_use]
pub fn allowed(result: &UiConfirmResult) -> bool {
    result.choice.as_deref() == Some(ALLOW)
}

/// Asks you whether an agent may run a tool: in its `chat`, or in Ruvi's
/// choice dialog. Runs on a blocking thread; cancels the question
/// if no answer arrives in time.
pub(crate) fn ask_user(
    runtime: &tokio::runtime::Handle,
    host: &Host,
    ask: &Value,
    chat: Option<InChat<'_>>,
) -> AskOutcome {
    let shown = match &chat {
        Some(chat) => card(ask, chat.at),
        None => dialog(ask),
    };
    let Some(dialog) = shown else {
        eprintln!("ruvi-harness: a tool's question is too long for the dialog");
        return AskOutcome::TooLong;
    };
    let (wait, (tx, answers)) = (wait(ask), channel());
    let listed = chat.map(
        |InChat {
             agent, questions, ..
         }| { questions.call(agent, ask, Instant::now() + wait, tx.clone()) },
    );
    let line = (tx, answers, listed.as_ref());
    match choose_on(line, runtime, host, &dialog, wait, || true) {
        Ok(result) if allowed(&result) => AskOutcome::Allowed,
        Ok(_) => AskOutcome::Denied,
        Err(problem) => problem,
    }
}

/// Shows `question` and returns what the user picked, if anything. Blocks up to `wait`, and then cancels the question.
pub(crate) fn choose(
    runtime: &tokio::runtime::Handle,
    host: &Host,
    question: &UiConfirmParams,
    wait: Duration,
) -> Result<UiConfirmResult, AskOutcome> {
    choose_while(runtime, host, question, wait, || true)
}

/// Like [`choose`], and cancels the question once `waits` says that nobody
/// waits for its answer any more.
pub(crate) fn choose_while(
    runtime: &tokio::runtime::Handle,
    host: &Host,
    question: &UiConfirmParams,
    wait: Duration,
    waits: impl FnMut() -> bool,
) -> Result<UiConfirmResult, AskOutcome> {
    let (tx, answers) = channel();
    choose_on((tx, answers, None), runtime, host, question, wait, waits)
}

/// Like [`choose_while`], and takes what comes first of the answers, which
/// can also come from where the question is `listed`.
fn choose_on(
    (tx, answers, listed): (Sender<Heard>, Receiver<Heard>, Option<&Listed>),
    runtime: &tokio::runtime::Handle,
    host: &Host,
    question: &UiConfirmParams,
    wait: Duration,
    mut waits: impl FnMut() -> bool,
) -> Result<UiConfirmResult, AskOutcome> {
    let (id, rx) = host
        .start_request(methods::UI_CONFIRM, question)
        .map_err(|err| AskOutcome::RpcError(err.message))?;
    runtime.spawn(async move {
        let answer = match rx.await {
            Ok(Ok(val)) => serde_json::from_value::<UiConfirmResult>(val)
                .map_err(|err| format!("bad answer to {}: {err}", methods::UI_CONFIRM)),
            Ok(Err(err)) => Err(err.message),
            Err(_) => Err("Ruvi is gone".to_owned()),
        };
        let _ = tx.send(Heard::Shown(answer));
    });
    let asked = Instant::now();
    let answer = loop {
        let left = wait.saturating_sub(asked.elapsed());
        match answers.recv_timeout(left.min(LOOK_EVERY)) {
            Err(RecvTimeoutError::Timeout) if asked.elapsed() < wait => {
                if !waits() {
                    host.cancel(id);
                    return Err(AskOutcome::Denied);
                }
            }
            answer => break answer,
        }
    };
    if let Some(listed) = listed {
        listed.close();
    }
    // One that was taken elsewhere at the last moment still counts.
    let answer = answer.or_else(|end| answers.try_recv().map_err(|_| end));
    match answer {
        Ok(Heard::Shown(Ok(res))) => Ok(res),
        Ok(Heard::Elsewhere(allow)) => {
            host.cancel(id);
            let choice = if allow { ALLOW } else { DENY };
            Ok(UiConfirmResult {
                choice: Some(choice.to_owned()),
            })
        }
        Ok(Heard::Shown(Err(msg))) => {
            eprintln!("ruvi-harness: cannot ask the user: {msg}");
            Err(AskOutcome::RpcError(msg))
        }
        Err(RecvTimeoutError::Timeout) => {
            host.cancel(id);
            Err(AskOutcome::TimedOut {
                timeout_secs: wait.as_secs(),
            })
        }
        Err(RecvTimeoutError::Disconnected) => {
            host.cancel(id);
            Err(AskOutcome::RpcError("Ruvi is gone".to_owned()))
        }
    }
}

#[cfg(test)]
#[path = "confirm_tests.rs"]
mod tests;
