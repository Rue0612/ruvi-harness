//! The agents that the project's chat opened (decision `0117`): which they
//! are, how their work ended and how many files wait for the user's review.
//! Code notes all of it, so telling how they are doing costs no tokens.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::lock;
use crate::agent_activity::AgentState;
use crate::agents::{AgentSlot, AgentTable};
use crate::chats::{Chat, ChatKey};

/// The `kind` of the `agent/output` that names an agent the turn opened.
pub const OPENED_OUTPUT: &str = "opened";
/// Most agents that one message of the user opens.
pub(crate) const MOST_AGENTS: usize = 5;

/// What the chat's AI hears when it opens an agent too late.
pub(crate) const CANCELLED_BY_USER: &str = "the user cancelled the answer";

/// How the last turn of an agent ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ended {
    /// It says that it is done.
    Done,
    /// An error or a limit ended it.
    Failed,
    /// The user stopped it.
    Stopped,
}

/// What `chat.json` keeps of an agent that the project's chat opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opened {
    /// `None` until its first turn ended. One that has none and doesn't run
    /// was cut short.
    pub ended: Option<Ended>,
    /// The files it changed that wait for the user's review.
    pub files: usize,
}

/// One of those agents.
#[derive(Clone, Debug)]
struct Entry {
    root: PathBuf,
    title: String,
    opened: Opened,
}

/// All of them, by chat.
#[derive(Clone, Debug, Default)]
pub(crate) struct OpenedAgents {
    agents: Arc<Mutex<HashMap<ChatKey, Entry>>>,
    /// The projects whose saved chats were looked at.
    read: Arc<Mutex<Vec<PathBuf>>>,
}

impl OpenedAgents {
    /// Learns which of the project's `chats` belong to such an agent. Reads
    /// them once, and says whether it did.
    pub(crate) fn read(&self, root: &Path, chats: impl FnOnce() -> Vec<Chat>) -> bool {
        let mut read = lock(&self.read);
        if read.iter().any(|known| known == root) {
            return false;
        }
        read.push(root.to_owned());
        for chat in chats() {
            self.learn(root, &chat);
        }
        true
    }

    /// Learns whether `chat`, as it was saved, belongs to such an agent.
    pub(crate) fn learn(&self, root: &Path, chat: &Chat) {
        let (Some(opened), Ok(key)) = (chat.opened, ChatKey::new(root, &chat.id)) else {
            return;
        };
        let title = || chat.title.clone().unwrap_or_default();
        lock(&self.agents).entry(key).or_insert_with(|| Entry {
            root: root.to_owned(),
            title: title(),
            opened,
        });
    }

    pub(crate) fn add(&self, key: &ChatKey, root: &Path, title: &str) {
        let entry = Entry {
            root: root.to_owned(),
            title: title.to_owned(),
            opened: Opened::default(),
        };
        lock(&self.agents).insert(key.clone(), entry);
    }

    pub(crate) fn forget(&self, key: &ChatKey) {
        lock(&self.agents).remove(key);
    }

    /// Every chat of such an agent.
    pub(crate) fn chats(&self) -> Vec<ChatKey> {
        lock(&self.agents).keys().cloned().collect()
    }

    pub(crate) fn has(&self, key: &ChatKey) -> bool {
        lock(&self.agents).contains_key(key)
    }

    /// Changes what is known of one, and returns it. `None` for any other
    /// agent.
    pub(crate) fn change(&self, key: &ChatKey, change: impl FnOnce(&mut Opened)) -> Option<Opened> {
        let mut agents = lock(&self.agents);
        let entry = agents.get_mut(key)?;
        change(&mut entry.opened);
        Some(entry.opened)
    }

    /// Each with its state now, for `agent/list`.
    pub(crate) fn list(&self, running: &AgentTable) -> Vec<Value> {
        let known: Vec<(ChatKey, Entry)> = {
            let agents = lock(&self.agents);
            let known = agents.iter();
            known.map(|(k, e)| (k.clone(), e.clone())).collect()
        };
        let mut listed: Vec<Value> = known
            .into_iter()
            .map(|(key, entry)| {
                let slot = running.get(&entry.root, key.id());
                json!({
                    "id": key.id(),
                    "repoRoot": entry.root,
                    "title": entry.title,
                    "state": state(entry.opened.ended, slot.as_deref()),
                    "files": entry.opened.files,
                })
            })
            .collect();
        listed.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        listed
    }
}

/// How such an agent is doing, in one word.
fn state(ended: Option<Ended>, slot: Option<&AgentSlot>) -> &'static str {
    let now = slot.map(|slot| slot.activity.doing().state);
    match (now, ended) {
        (Some(AgentState::Waiting), _) => "waiting",
        (Some(AgentState::Working), _) | (Some(AgentState::Idle), None) => "working",
        (_, Some(Ended::Done)) => "done",
        (_, Some(Ended::Failed)) => "failed",
        (None, None) | (_, Some(Ended::Stopped)) => "stopped",
    }
}

/// The user's message that the project's chat answers, for the agents it
/// opens, and which those are.
#[derive(Debug)]
pub(crate) struct Message {
    /// Word for word.
    pub(crate) prompt: String,
    pub(crate) marked: Vec<crate::agent_chat_read::MarkedMessage>,
    pub(crate) images: Vec<PathBuf>,
    /// What the chat's AI hears of the goal that the message is about.
    pub(crate) subject: Option<String>,
    /// The user doesn't want the answer any more. Seen before a turn starts.
    pub(crate) cancelled: Arc<AtomicBool>,
    /// `None` once the answer ended.
    opened: Mutex<Option<Vec<(String, String)>>>,
}

impl Message {
    pub(crate) fn new(req: &crate::supervisor_agent::AgentPromptParams) -> Self {
        Self {
            prompt: req.prompt.clone(),
            marked: req.marked.clone(),
            images: req.images.clone(),
            subject: None,
            cancelled: Arc::default(),
            opened: Mutex::new(Some(Vec::new())),
        }
    }

    /// The message is about a goal, which `subject` tells.
    pub(crate) fn about(self, subject: Option<String>) -> Self {
        Self { subject, ..self }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Opens one more agent with `open`, which returns its id, for `title`.
    /// One at a time, so the end of the answer waits for it.
    ///
    /// # Errors
    /// When the answer is over, cancelled or opened enough, or `open` fails.
    pub(crate) fn open_one(
        &self,
        title: &str,
        open: impl FnOnce() -> Result<String, String>,
    ) -> Result<String, String> {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        let opened = opened.as_mut().ok_or("the answer is over")?;
        // The user may have cancelled while another agent started.
        if self.is_cancelled() {
            return Err(CANCELLED_BY_USER.to_owned());
        }
        if opened.len() >= MOST_AGENTS {
            return Err(format!(
                "this message opened {MOST_AGENTS} agents already, and one message can't open more"
            ));
        }
        let id = open()?;
        opened.push((id.clone(), title.to_owned()));
        Ok(id)
    }

    /// The answer is over: no agent opens any more. What the chat is told of
    /// those that did.
    pub(crate) fn close(&self) -> Vec<String> {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        let opened = opened.take().unwrap_or_default().into_iter();
        opened
            .map(|(id, title)| json!({ "id": id, "title": title }).to_string())
            .collect()
    }
}

#[cfg(test)]
#[path = "opened_tests.rs"]
mod tests;
