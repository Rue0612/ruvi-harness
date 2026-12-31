//! The agents that the project's chat opened (decision `0117`): which they
//! are, how their work ended and how many files wait for the user's review.
//! Code notes all of it, so telling how they are doing costs no tokens.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::team::{AccessLimits, Asked, Asks, Call, TeamError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::lock;
use crate::agent_activity::AgentState;
use crate::agents::{AgentSlot, AgentTable};
use crate::allowed::requests::Who;
use crate::chats::{Chat, ChatKey};
use crate::team_asks::{call_hash, call_json};

/// The `kind` of the `agent/output` that names an agent the turn opened.
pub const OPENED_OUTPUT: &str = "opened";
/// The `kind` of the `agent/output` that says why the chat answers although
/// the user wrote nothing (decision `0139`).
pub const WOKE_OUTPUT: &str = "woke";
/// Starts the id of a plan on the line under an answer. No agent has such an
/// id.
pub const PLAN_LINE: &str = "plan:";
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opened {
    /// `None` until its first turn ended. One that has none and doesn't run
    /// was cut short.
    pub ended: Option<Ended>,
    /// The files it changed that wait for the user's review.
    pub files: usize,
    /// What it may do only with the user's yes (decision `0118`).
    pub asks: Asks,
    /// How many commands it asked for since its last turn started.
    pub access_asked: usize,
    /// The user's answers that it did not hear yet.
    pub news: Vec<String>,
}

/// One of those agents.
#[derive(Clone, Debug)]
struct Entry {
    root: PathBuf,
    title: String,
    opened: Opened,
    /// Something makes it go on with the user's answers.
    goes_on: bool,
}

impl Entry {
    /// The agent hears `news` when it goes on. Returns whether the caller has
    /// to make it: `false` when something does already.
    fn hears(&mut self, news: String) -> bool {
        self.opened.news.push(news);
        self.opened.ended = None;
        !std::mem::replace(&mut self.goes_on, true)
    }
}

/// All of them, by chat.
#[derive(Clone, Debug, Default)]
pub(crate) struct OpenedAgents {
    agents: Arc<Mutex<HashMap<ChatKey, Entry>>>,
    /// The projects whose saved chats were looked at.
    read: Arc<Mutex<Vec<PathBuf>>>,
    /// Held to end one that rests, and to answer it.
    closing: Arc<Mutex<()>>,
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
        let (Some(opened), Ok(key)) = (chat.opened.clone(), ChatKey::new(root, &chat.id)) else {
            return;
        };
        let title = || chat.title.clone().unwrap_or_default();
        lock(&self.agents).entry(key).or_insert_with(|| Entry {
            root: root.to_owned(),
            title: title(),
            opened,
            goes_on: false,
        });
    }

    pub(crate) fn add(&self, key: &ChatKey, root: &Path, title: &str) {
        let entry = Entry {
            root: root.to_owned(),
            title: title.to_owned(),
            opened: Opened::default(),
            goes_on: false,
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

    fn with<T>(&self, key: &ChatKey, change: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        lock(&self.agents).get_mut(key).map(change)
    }

    /// Changes what is known of one. `None` for any other agent.
    pub(crate) fn change<T>(
        &self,
        key: &ChatKey,
        change: impl FnOnce(&mut Opened) -> T,
    ) -> Option<T> {
        self.with(key, |entry| change(&mut entry.opened))
    }

    /// What is known of one.
    pub(crate) fn get(&self, key: &ChatKey) -> Option<Opened> {
        self.change(key, |opened| opened.clone())
    }

    /// While this is held, none ends because it rests, and none hears an
    /// answer.
    pub(crate) fn closing(&self) -> MutexGuard<'_, ()> {
        lock(&self.closing)
    }

    /// One wants to make `call`.
    pub(crate) fn ask(&self, key: &ChatKey, call: Call) -> Option<Asked> {
        self.change(key, |opened| {
            let yes = call.told(true);
            let asked = opened.asks.ask(call);
            if asked == Asked::Allowed {
                // It must not hear of a yes that it used.
                opened.news.retain(|news| *news != yes);
            }
            asked
        })
    }

    /// The user answers the call with `hash`. Returns whether the caller has
    /// to make the agent go on: `false` when something does already.
    ///
    /// # Errors
    /// When no such call waits.
    pub(crate) fn answer(&self, key: &ChatKey, hash: &str, allow: bool) -> Result<bool, TeamError> {
        let answer = |entry: &mut Entry| {
            let opened = &mut entry.opened;
            let read = opened.asks.open().find(|call| call_hash(call) == hash);
            let call = read.cloned().ok_or(TeamError::NotAsked)?;
            opened.asks.answer(&call, allow)?;
            Ok(entry.hears(call.told(allow)))
        };
        self.with(key, answer).unwrap_or(Err(TeamError::NotAsked))
    }

    /// One needs the user for a command (decision `0102`). `None` for any
    /// other agent, and otherwise whether the user is asked.
    pub(crate) fn request(&self, key: &ChatKey, call: Call, limits: AccessLimits) -> Option<bool> {
        self.change(key, |opened| {
            opened.asks.request(call, &mut opened.access_asked, limits)
        })
    }

    /// The user answered the request `call`. It hears `news`, if any: a no is
    /// never told. `allow` runs before, only while the request waits. Returns
    /// what [`Self::answer`] does, or `None` when no such request waits.
    ///
    /// # Errors
    /// That of `allow`. The request waits on then.
    pub(crate) fn answer_request<E>(
        &self,
        key: &ChatKey,
        call: &Call,
        news: Option<String>,
        allow: impl FnOnce() -> Result<(), E>,
    ) -> Result<Option<bool>, E> {
        let answer = |entry: &mut Entry| {
            let mut asks = entry.opened.asks.clone();
            if asks.answer_request(call).is_err() {
                return Ok(None);
            }
            allow()?;
            entry.opened.asks = asks;
            Ok(Some(news.is_some_and(|news| entry.hears(news))))
        };
        self.with(key, answer).unwrap_or(Ok(None))
    }

    /// The requests for commands that wait, with whose they are.
    pub(crate) fn requests(&self) -> Vec<(Who, Call)> {
        let agents = lock(&self.agents);
        let of_agent = |(key, entry): (&ChatKey, &Entry)| {
            let who = Who::new(&entry.root, key.id());
            let its = entry.opened.asks.open().filter(|call| call.is_access());
            its.map(|call| (who.clone(), call.clone()))
                .collect::<Vec<_>>()
        };
        agents.iter().flat_map(of_agent).collect()
    }

    /// Whether one has answers to hear.
    pub(crate) fn has_news(&self, key: &ChatKey) -> bool {
        self.change(key, |opened| !opened.news.is_empty()) == Some(true)
    }

    /// A turn of one starts: what it hears of the user's answers.
    pub(crate) fn turn_starts(&self, key: &ChatKey) -> Vec<String> {
        let heard = self.change(key, |opened| {
            opened.access_asked = 0;
            opened.asks.starts_turn();
            opened.asks.are_known();
            std::mem::take(&mut opened.news)
        });
        heard.unwrap_or_default()
    }

    /// Whether one has nothing to go on with. Then nothing makes it go on any
    /// more.
    pub(crate) fn rests(&self, key: &ChatKey) -> bool {
        let rests = self.with(key, |entry| {
            entry.goes_on = !entry.opened.news.is_empty();
            !entry.goes_on
        });
        rests.unwrap_or(true)
    }

    /// One can't go on. It hears the answers with the user's next message.
    pub(crate) fn cannot_go_on(&self, key: &ChatKey) {
        self.with(key, |entry| {
            entry.goes_on = false;
            entry.opened.ended.get_or_insert(Ended::Failed);
        });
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
                    "state": state(&entry, slot.as_deref()),
                    "files": entry.opened.files,
                    "asks": calls(&entry.opened),
                })
            })
            .collect();
        listed.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        listed
    }
}

/// The calls that wait for a yes. The requests for commands are listed with
/// those of any other agent.
fn calls(opened: &Opened) -> Vec<Value> {
    let calls = opened.asks.open().filter(|call| !call.is_access());
    calls.map(call_json).collect()
}

/// How such an agent is doing, in one word.
fn state(entry: &Entry, slot: Option<&AgentSlot>) -> &'static str {
    let now = slot.map(|slot| slot.activity.doing().state);
    if entry.opened.asks.open().next().is_some() {
        return "waiting";
    }
    if entry.goes_on && now != Some(AgentState::Waiting) {
        return "working";
    }
    match (now, entry.opened.ended) {
        (Some(AgentState::Waiting), _) => "waiting",
        (Some(AgentState::Working), _) | (Some(AgentState::Idle), None) => "working",
        (_, Some(Ended::Done)) => "done",
        (_, Some(Ended::Failed)) => "failed",
        (None, None) | (_, Some(Ended::Stopped)) => "stopped",
    }
}

/// The user's message that the project's chat answers, for the agents it
/// opens, and which those are. Or what the harness tells it in the place of
/// one.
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
    /// Said in the chat when the user wrote nothing: why it answers.
    pub(crate) woke: Option<String>,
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
            woke: None,
            opened: Mutex::new(Some(Vec::new())),
        }
    }

    /// The message is about a goal, which `subject` tells.
    pub(crate) fn about(self, subject: Option<String>) -> Self {
        Self { subject, ..self }
    }

    /// No message of the user: the chat hears `prompt` from the harness, and
    /// shows `why`. No agent opens for it.
    pub(crate) fn waking(prompt: &str, why: String) -> Self {
        Self {
            prompt: prompt.to_owned(),
            marked: Vec::new(),
            images: Vec::new(),
            subject: None,
            cancelled: Arc::default(),
            woke: Some(why),
            opened: Mutex::new(Some(Vec::new())),
        }
    }

    /// The answer has the plan of `goal`, called `name`: it gets a line under
    /// it, once.
    pub(crate) fn names_plan(&self, goal: &str, name: &str) {
        let line = (format!("{PLAN_LINE}{goal}"), name.to_owned());
        if let Some(opened) = lock(&self.opened).as_mut()
            && opened.iter().all(|(id, _)| *id != line.0)
        {
            opened.push(line);
        }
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
        let agents = opened.iter().filter(|(id, _)| !id.starts_with(PLAN_LINE));
        if agents.count() >= MOST_AGENTS {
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
