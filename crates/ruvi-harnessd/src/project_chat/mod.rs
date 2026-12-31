//! The project's one chat (decision `0110`): the user asks there about all of
//! the project, and its agent only reads.
//!
//! Its agent runs only while it answers, so it takes no place of the other
//! agents and no memory between two messages. For the user it is one
//! conversation; the provider gets a new, short one after a pause or when the
//! old one is big (`renew`), and hears then what it has to know (`told`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::agent_stop::cancel_turn;
use crate::agents::AgentSlot;
use crate::chats::ChatKey;

pub mod opened;
pub(crate) mod renew;
pub(crate) mod status;
pub(crate) mod subject;
pub(crate) mod told;
pub(crate) mod tools;
pub(crate) mod unsaved;

use opened::{Message, OpenedAgents};

/// The id of the project's chat and of its agent. No other agent can get it:
/// those are numbered from 1.
pub const PROJECT_CHAT: &str = "project-chat-0";
/// The title of that chat. It is no message, so that no text of the chat is
/// kept with it.
pub const TITLE: &str = "Project chat";

/// The project chats that answer now, and the messages that are only in
/// memory.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProjectChats {
    pub(crate) unsaved: unsaved::Unsaved,
    /// The agents that they opened.
    pub(crate) agents: OpenedAgents,
    /// One answer at a time in each chat.
    turns: Arc<Mutex<HashMap<ChatKey, Arc<Mutex<()>>>>>,
    answering: Arc<Mutex<HashMap<ChatKey, Answering>>>,
    /// The last turn of each chat that no message of the user started, with
    /// the chat's project (decision `0139`).
    woken: Arc<Mutex<HashMap<ChatKey, (PathBuf, String)>>>,
}

/// The answer that runs in a chat.
#[derive(Clone)]
struct Answering {
    /// The user doesn't want it any more. That of the message, when there is
    /// one.
    cancelled: Arc<AtomicBool>,
    /// The user's message. None when the answer is for one of the harness's
    /// screens.
    message: Option<Arc<Message>>,
    /// Its agent, once that started.
    agent: Option<Arc<AgentSlot>>,
}

impl std::fmt::Debug for Answering {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answering")
            .field("started", &self.agent.is_some())
            .finish_non_exhaustive()
    }
}

/// An answer from its first step to its last. Dropped, its agent ends.
pub(crate) struct Answer<'a> {
    chats: &'a ProjectChats,
    key: ChatKey,
    pub(crate) cancelled: Arc<AtomicBool>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ProjectChats {
    /// Held while the chat answers.
    pub(crate) fn turn(&self, key: &ChatKey) -> Arc<Mutex<()>> {
        Arc::clone(lock(&self.turns).entry(key.clone()).or_default())
    }

    /// An answer starts. The caller has the [`Self::turn`].
    pub(crate) fn answer(&self, key: &ChatKey, message: Option<Arc<Message>>) -> Answer<'_> {
        let of_message = message.as_ref().map(|one| Arc::clone(&one.cancelled));
        let cancelled = of_message.unwrap_or_default();
        let answering = Answering {
            cancelled: Arc::clone(&cancelled),
            message,
            agent: None,
        };
        lock(&self.answering).insert(key.clone(), answering);
        Answer {
            chats: self,
            key: key.clone(),
            cancelled,
        }
    }

    /// The kept turn `turn` of the project at `root` runs without a message of
    /// the user.
    pub(crate) fn woke(&self, key: &ChatKey, root: &Path, turn: &str) {
        lock(&self.woken).insert(key.clone(), (root.to_owned(), turn.to_owned()));
    }

    /// Those turns, with their projects.
    pub(crate) fn woken(&self) -> Vec<(ChatKey, PathBuf, String)> {
        let woken = lock(&self.woken);
        let woken = woken.iter();
        woken
            .map(|(key, (root, turn))| (key.clone(), root.clone(), turn.clone()))
            .collect()
    }

    fn find(&self, key: &ChatKey) -> Option<Answering> {
        lock(&self.answering).get(key).cloned()
    }

    /// The message that the chat answers now. `None` when it answers none, or
    /// the user doesn't want the answer any more.
    pub(crate) fn message(&self, key: &ChatKey) -> Option<Arc<Message>> {
        let answering = self.find(key)?;
        answering.message.filter(|message| !message.is_cancelled())
    }

    /// Whether the chat answers now.
    pub(crate) fn is_answering(&self, key: &ChatKey) -> bool {
        self.find(key).is_some()
    }

    /// Ends the answer in the chat as the user asks, also when its agent only
    /// starts.
    ///
    /// # Errors
    /// When its agent can't be told.
    pub(crate) fn cancel(&self, key: &ChatKey) -> Result<(), String> {
        let Some(answering) = self.find(key) else {
            return Ok(());
        };
        answering.cancelled.store(true, Ordering::Release);
        answering.agent.map_or(Ok(()), |agent| {
            cancel_turn(&agent.cancel).map_err(|err| err.to_string())
        })
    }

    /// Ends the answer in the chat and its agent.
    pub(crate) fn stop(&self, key: &ChatKey) {
        if let Some(answering) = self.find(key) {
            answering.cancelled.store(true, Ordering::Release);
            if let Some(agent) = answering.agent {
                agent.stop();
            }
        }
    }

    /// Ends every answer.
    pub(crate) fn stop_all(&self) {
        let keys: Vec<ChatKey> = lock(&self.answering).keys().cloned().collect();
        for key in &keys {
            self.stop(key);
        }
    }
}

impl Answer<'_> {
    /// Its agent started. One that was stopped meanwhile ends at once.
    pub(crate) fn has(&self, agent: &Arc<AgentSlot>) {
        if let Some(answering) = lock(&self.chats.answering).get_mut(&self.key) {
            answering.agent = Some(Arc::clone(agent));
        }
    }

    /// Whether the user doesn't want it any more.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl Drop for Answer<'_> {
    fn drop(&mut self) {
        let ended = lock(&self.chats.answering).remove(&self.key);
        if let Some(agent) = ended.and_then(|answering| answering.agent) {
            agent.stop();
        }
    }
}
