//! The agent and model of one chat (harness decision `0042`): shown under
//! it, and changed from the window of AI models.

use ruvi_plugin_sdk::protocol::{
    InputRef, Style, UiInputKeyParams, UiInputStatusParams, ViewKey, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use std::path::Path;

use serde_json::{Value, json};

use super::project::answers;
use super::{Chats, Start, Target};
use crate::chat_output;
use crate::limits_view::Agent;
use crate::mode::{Mode, span, view_key};
use crate::models_rows::Choice;
use crate::models_view::{For, Who, ask};

/// What the box sends for the key that opens the window.
pub(super) const CHANGE_AI: &str = "ai";
/// What it sends for the key that opens the spending limits.
const CHANGE_LIMIT: &str = "limit";

/// What the agent of `target` runs and whether it accepts image attachments.
pub(super) struct Running {
    pub(super) choice: Option<Choice>,
    pub(super) supports_images: bool,
}

/// What the agent of `target` runs, or ran last if it ended, along with
/// whether its running backend accepts images (defaulting to `true` when
/// unknown).
pub(super) async fn running(target: &Target) -> Running {
    if target.is_project() {
        return Running {
            choice: answers(target).await,
            supports_images: true,
        };
    }
    if let Some(agent) = listed(target).await {
        return Running {
            choice: choice(&agent, "backend"),
            supports_images: agent["supportsImages"].as_bool().unwrap_or(true),
        };
    }
    let params = json!({ "repoPath": target.project_root });
    let choice = ask(&target.socket, "chat/list", params)
        .await
        .ok()
        .and_then(|list| {
            let mut chats = list["chats"].as_array()?.iter();
            choice(
                chats.find(|c| c["id"].as_str() == Some(&target.id))?,
                "backend",
            )
        });
    Running {
        choice,
        supports_images: true,
    }
}

/// Resolves the agent choice and image support for a newly opened chat.
pub(super) async fn open_info(target: &Target, start: &Start) -> (Option<Choice>, bool) {
    if start.keys.change_model.is_empty() {
        return (None, true);
    }
    let info = running(target).await;
    (info.choice, info.supports_images)
}

/// What the agent of `target` runs, or ran last if it ended, when the daemon
/// says.
pub(crate) async fn runs(target: &Target) -> Option<Choice> {
    running(target).await.choice
}

/// The agent of `target` in `agent/list`, while it runs.
async fn listed(target: &Target) -> Option<Value> {
    let list = ask(&target.socket, "agent/list", Value::Null).await.ok()?;
    let mut agents = list["agents"].as_array()?.iter();
    let found = agents.find(|a| {
        a["id"].as_str() == Some(&target.id)
            && a["repoRoot"].as_str().map(Path::new) == Some(&target.project_root)
    });
    found.cloned()
}

pub(super) fn choice(of: &Value, agent: &str) -> Option<Choice> {
    Some(Choice {
        agent: of[agent].as_str()?.to_owned(),
        model: of["model"].as_str().map(str::to_owned),
    })
}

/// Shows `mode`, and the agent and model, in the statusline. An older Ruvi
/// has no place for it. The project's chat has no mode.
pub(super) fn show_status(
    host: &Host,
    input: u64,
    target: &Target,
    mode: Mode,
    ai: Option<&Choice>,
) {
    let mut status = Vec::new();
    if !target.is_project() {
        status.push(mode.span());
    }
    if let Some(ai) = ai {
        let between = if status.is_empty() { "" } else { " · " };
        let ai = format!("{between}{}", ai.name());
        status.push(span(ai, Style::Muted));
    }
    let host = host.clone();
    tokio::spawn(async move {
        let params = UiInputStatusParams {
            input: InputRef(input),
            status,
        };
        let shown = host.request::<_, Value>(methods::UI_INPUT_STATUS, &params);
        if let Err(err) = shown.await {
            eprintln!("ruvi-harness: cannot show the mode: {err}");
        }
    });
}

impl Chats {
    /// The chat whose box asks for the window of AI models with a
    /// `ui/input/key`.
    pub fn asks_ai(&self, params: &Value) -> Option<For> {
        let UiInputKeyParams {
            input: InputRef(input),
            action,
        } = serde_json::from_value(params.clone()).ok()?;
        let chats = self.lock();
        let chat = chats.get(&input).filter(|_| action == CHANGE_AI)?;
        Some(For {
            who: Who::Chat(input),
            now: chat.ai.clone(),
        })
    }

    /// The agent of the chat whose box asks for the spending limits with a
    /// `ui/input/key`.
    pub fn asks_limits(&self, params: &Value) -> Option<Agent> {
        let UiInputKeyParams {
            input: InputRef(input),
            action,
        } = serde_json::from_value(params.clone()).ok()?;
        let chats = self.lock();
        let chat = chats.get(&input).filter(|_| action == CHANGE_LIMIT)?;
        Some(Agent {
            root: chat.target.project_root.clone(),
            id: chat.target.id.clone(),
        })
    }

    /// The box of the open chat with agent `id` of the project at `root`.
    pub fn box_of(&self, root: &Path, id: &str) -> Option<u64> {
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let root = real(root);
        let chats = self.lock();
        let mut all = chats.iter();
        let found = all.find(|(_, c)| c.target.id == id && real(&c.target.project_root) == root);
        found.map(|(input, _)| *input)
    }

    /// Changes what the chat in box `input` runs, and says so in it.
    pub async fn change_ai(&self, host: &Host, input: u64, to: Choice) {
        let found = self
            .lock()
            .get(&input)
            .map(|chat| (chat.target.clone(), chat.ai.clone(), chat.feed.clone()));
        let Some((target, before, feed)) = found else {
            return;
        };
        if before.as_ref() == Some(&to) {
            return;
        }
        let other = before.is_none_or(|before| before.agent != to.agent);
        if other {
            feed.show(chat_output::note(
                "ai",
                &format!("{} is starting…", to.agent),
            ));
        }
        // Another agent takes the place of a running one.
        if other && listed(&target).await.is_none() {
            let its = json!({ "repoPath": target.project_root, "id": target.id });
            if let Err(problem) = ask(&target.socket, "chat/continue", its).await {
                feed.show(chat_output::note("error", &problem));
                return;
            }
        }
        let params = json!({
            "repoPath": target.project_root,
            "id": target.id,
            "agent": to.agent,
            "model": to.model,
        });
        if let Err(problem) = ask(&target.socket, "agent/model", params).await {
            feed.show(chat_output::note("error", &problem));
            return;
        }
        let told = if other {
            format!(
                "{} goes on from here; it reads the messages above",
                to.name()
            )
        } else {
            format!("{} from your next message", to.name())
        };
        feed.show(chat_output::note("ai", &told));
        let mut chats = self.lock();
        if let Some(chat) = chats.get_mut(&input) {
            chat.ai = Some(to);
            show_status(host, input, &chat.target, chat.mode, chat.ai.as_ref());
        }
    }
}

/// The keys of a chat's text box.
pub(super) fn box_keys(target: &Target, start: &Start) -> Vec<ViewKey> {
    let mut keys = Vec::new();
    if !target.is_project() {
        keys.push(Mode::key(&start.keys.switch_mode));
    }
    if !start.keys.change_model.is_empty() {
        keys.push(view_key(&start.keys.change_model, CHANGE_AI, "AI"));
    }
    if !start.keys.change_limit.is_empty() {
        keys.push(view_key(&start.keys.change_limit, CHANGE_LIMIT, "limits"));
    }
    keys
}
