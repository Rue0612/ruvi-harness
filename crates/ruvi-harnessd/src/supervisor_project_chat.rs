//! The project's one chat on [`Supervisor`] (decision `0110`): starts its
//! agent for one answer and ends it again, picks its AI, and forgets what is
//! too old.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::AgentSlot;
use crate::chats::messages::Block;
use crate::chats::{Chat, ChatError, ChatKey, Talk, WhyUnread, WorksFor, now};
use crate::last_agent;
use crate::models::{ModelChoice, ModelUse};
use crate::peer::PeerAsk;
use crate::project_chat::opened::Message;
use crate::project_chat::renew::{rested, start_again, starts_again};
use crate::project_chat::{PROJECT_CHAT, TITLE, told};
use crate::supervisor::{
    AGENT_ERROR, CHAT_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND, RpcError, RpcResult, Supervisor,
    WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_agent::AgentPromptParams;
use crate::supervisor_start::Reads;
use crate::worktrees::{AgentWorktree, WorktreeStore};

/// How every method here starts.
pub(crate) const PROJECT_CHAT_METHODS: &str = "project_chat/";
/// The event of a turn that is a call of a tool.
const TOOL_CALL: &str = "tool_call";
const NO_AGENT: &str = "no agent can answer in the project's chat: add one to the config, or \
    choose one for the orchestrator in the AI models";
const ONLY_ANSWERS: &str = "the project's chat has no agent of its own to go on with: it starts \
    one for each answer";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenParams {
    repo_path: PathBuf,
    /// Makes the chat when there is none.
    #[serde(default)]
    create: bool,
}

/// Whether `id` is the project's chat.
pub(crate) fn is_project_chat(id: &str) -> bool {
    id == PROJECT_CHAT
}

/// The answer to what only an agent with a worktree of its own can do.
pub(crate) fn only_answers() -> RpcError {
    (INVALID_PARAMS, ONLY_ANSWERS.to_owned())
}

impl Supervisor {
    pub(crate) fn dispatch_project_chat(&self, method: &str, params: Value) -> RpcResult {
        match method {
            "project_chat/open" => self.handle_project_chat_open(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    /// Says whether the project has its chat, and which AI answers there.
    fn handle_project_chat_open(&self, params: Value) -> RpcResult {
        let req: OpenParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        let key = project_key_of(&root)?;
        let choice = self.project_chat_ai();
        // The lines of the agents that the chat opened, from before.
        let saved = || self.chats.list(&root).unwrap_or_default();
        if self.project_chats.agents.read(&root, saved) {
            self.agents.changes().tell();
        }
        let mut is_there = match self.chats.load(&key) {
            Ok(_) => true,
            // Its messages may be only in memory.
            Err(ChatError::NotFound(_)) => !self.project_chats.unsaved.all(&key).is_empty(),
            Err(err) => return Err(err_code(CHAT_ERROR)(err)),
        };
        if !is_there && req.create {
            let choice = choice.clone().ok_or_else(no_agent)?;
            let hold = self.chats.hold(&key).map_err(err_code(CHAT_ERROR))?;
            self.chats
                .store(&hold, &new_chat(choice))
                .map_err(err_code(CHAT_ERROR))?;
            is_there = true;
        }
        Ok(json!({
            "id": PROJECT_CHAT,
            "isThere": is_there,
            "agent": choice.as_ref().map(|choice| &choice.agent),
            "model": choice.as_ref().and_then(|choice| choice.model.as_ref()),
        }))
    }

    /// Which AI answers in the project's chat.
    pub(crate) fn project_chat_ai(&self) -> Option<ModelChoice> {
        self.ai_for(ModelUse::Orchestrator)
    }

    /// The AI for `what` when the user names none: the one chosen for it, or
    /// else the default, the agent started last, or the first one that
    /// starts.
    pub(crate) fn ai_for(&self, what: ModelUse) -> Option<ModelChoice> {
        let alone = |agent| ModelChoice { agent, model: None };
        self.chosen_model(what)
            .or_else(|| {
                let last = last_agent::load(&self.shared);
                last.filter(|agent| self.can_start(agent)).map(alone)
            })
            .or_else(|| {
                let mut agents = self.config.agents.keys();
                agents
                    .find(|agent| self.can_start(agent))
                    .cloned()
                    .map(alone)
            })
    }

    /// Whether the messages of the project's chat stay off the disk.
    pub(crate) const fn keeps_project_chat_in_memory(&self) -> bool {
        self.config.saved_chats_days == 0
    }

    /// Every message of the project's chat.
    pub(crate) fn project_blocks(&self, key: &ChatKey) -> Vec<Block> {
        if self.keeps_project_chat_in_memory() {
            return self.project_chats.unsaved.all(key);
        }
        self.chats.all_blocks(key).unwrap_or_else(|err| {
            tell(key, &err);
            Vec::new()
        })
    }

    /// Answers one message in the project's chat: its agent starts, answers
    /// and ends.
    pub(crate) fn answer_in_project_chat(
        &self,
        req: AgentPromptParams,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        let message = Message::new(&req);
        self.answer_message(message, req, peer)
    }

    /// Answers `message`, which `req` sends to the agent.
    pub(crate) fn answer_message(
        &self,
        message: Message,
        mut req: AgentPromptParams,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let key = project_key_of(store.repo_root())?;
        let turn = self.project_chats.turn(&key);
        // It guards no data, so a panic elsewhere left nothing half done.
        let _one = turn.lock().unwrap_or_else(PoisonError::into_inner);
        let subject = req.goal.as_deref();
        let subject = subject.map(|goal| self.subject(store.repo_root(), goal));
        let message = Arc::new(message.about(subject.transpose()?));
        let answer = self.project_chats.answer(&key, Some(Arc::clone(&message)));
        req.message = Some(message);
        // It only reads, whatever the client asks for.
        req.mode = Some(ExecutionMode::Plan);
        req.confirm = false;
        req.cancelled = Some(Arc::clone(&answer.cancelled));
        let slot = self.start_to_answer(&store, &key, &req.prompt)?;
        let slot = Arc::new(slot);
        answer.has(&slot);
        let answered = if req.keep {
            self.prompt_kept(&slot, req, peer)
        } else {
            self.prompt(&slot, req, peer)
        };
        self.note_answer(&key, &slot, &answered);
        // Its memory goes only once nothing uses it.
        drop(answer);
        drop(slot);
        if self.keeps_project_chat_in_memory() {
            self.forget_talk(&key);
        }
        answered
    }

    /// Starts the agent for a message: in the conversation it had, or in a
    /// new one when it is time for that or the old one doesn't open.
    fn start_to_answer(
        &self,
        store: &WorktreeStore,
        key: &ChatKey,
        prompt: &str,
    ) -> Result<AgentSlot, RpcError> {
        let choice = self.project_chat_ai().ok_or_else(no_agent)?;
        let mut chat = match self.chats.load(key) {
            Err(ChatError::NotFound(_)) => new_chat(choice.clone()),
            chat => chat.map_err(err_code(CHAT_ERROR))?,
        };
        let is_new = starts_again(&chat, &choice, now());
        if is_new {
            start_again(&mut chat);
        }
        (chat.backend, chat.model) = (choice.agent, choice.model);
        let saved = self.saved_start(store).map_err(err_code(WORKTREE_ERROR))?;
        let worktree = self.files_to_read(store, PROJECT_CHAT, &saved)?;
        match self.start_in_project_chat(store, &worktree, &saved, &chat, prompt) {
            Err((AGENT_ERROR, why)) if !is_new => {
                eprintln!("ruvi-harnessd: the project's chat starts a new conversation: {why}");
                start_again(&mut chat);
                self.start_in_project_chat(store, &worktree, &saved, &chat, prompt)
            }
            started => started,
        }
    }

    /// The worktree that the agent `id` only reads, with the files of the
    /// commit `saved`.
    pub(crate) fn files_to_read(
        &self,
        store: &WorktreeStore,
        id: &str,
        saved: &str,
    ) -> Result<AgentWorktree, RpcError> {
        let problem = |err| err_code(WORKTREE_ERROR)(err);
        if store.get(id).map_or(true, |worktree| worktree.missing) {
            self.make_room(store)?;
        }
        store.unlock_left(id).map_err(problem)?;
        let (worktree, _) = store
            .get_or_remake(id, || Ok(saved.to_owned()))
            .map_err(problem)?;
        store.put_at(&worktree, saved).map_err(problem)?;
        Ok(worktree)
    }

    fn start_in_project_chat(
        &self,
        store: &WorktreeStore,
        worktree: &AgentWorktree,
        saved: &str,
        chat: &Chat,
        prompt: &str,
    ) -> Result<AgentSlot, RpcError> {
        let config = self.agent_config(&chat.backend)?;
        let key = project_key_of(store.repo_root())?;
        let hold = self.chats.hold(&key).map_err(err_code(CHAT_ERROR))?;
        // The memories of the conversations before it go.
        let forgotten = self.chats.forget_other_memories(&key, chat.memory);
        if let Err(err) = forgotten {
            tell(&key, &err);
        }
        let told = (!chat.has_session()).then(|| {
            let state = self.project_lines(store.repo_root());
            told::tell(
                &state,
                &self.project_blocks(&key),
                prompt,
                self.config.teams,
            )
        });
        self.start_reading(
            (store, worktree, &config),
            hold,
            chat,
            (saved, Reads::project(told)),
        )
    }

    /// Keeps how big the conversation is after an answer.
    fn note_answer(&self, key: &ChatKey, slot: &AgentSlot, answered: &RpcResult) {
        let Ok(answered) = answered else {
            return;
        };
        let events = answered["report"]["events"].as_array();
        let calls = events.map_or(0, |events| {
            events.iter().filter(|e| e["type"] == TOOL_CALL).count()
        });
        let spent = slot.spend().spent();
        let kept = self.chats.change(key, |chat| {
            chat.talk = chat.talk.after(spent, calls);
            chat.last_used = now();
        });
        if let Err(err) = kept {
            tell(key, &err);
        }
    }

    /// Forgets the provider's conversation in the chat now, its files
    /// included. An answer that runs keeps it.
    pub(crate) fn forget_talk(&self, key: &ChatKey) {
        let Ok(_hold) = self.chats.hold(key) else {
            return;
        };
        let mut memory = None;
        let changed = self.chats.change(key, |chat| {
            start_again(chat);
            memory = Some(chat.memory);
        });
        let forgotten = changed.and_then(|()| {
            let kept = memory.unwrap_or_default();
            Ok(self.chats.forget_other_memories(key, kept)?)
        });
        if let Err(err) = forgotten {
            tell(key, &err);
        }
    }

    /// Forgets what is too old in every project's chat: each message alone,
    /// and the provider's conversation once the user made a pause.
    pub(crate) fn tidy_project_chats(&self) {
        let now = now();
        self.project_chats.unsaved.forget_old(now);
        for key in self.chats.project_chats() {
            let Ok(chat) = self.chats.load(&key) else {
                continue;
            };
            if chat.has_session() && rested(&chat, now) {
                self.forget_talk(&key);
            }
            let days = self.config.saved_chats_days;
            if let Err(err) = self.chats.forget_old(&key, days, now) {
                tell(&key, &err);
            }
        }
    }

    /// Ends the answer that runs in the chat of `key`, and waits for it.
    pub(crate) fn stop_project_answer(&self, key: &ChatKey) {
        self.project_chats.stop(key);
        let turn = self.project_chats.turn(key);
        drop(turn.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Forgets what the project's chat has besides its directory.
    pub(crate) fn forget_project_chat(&self, store: &WorktreeStore, key: &ChatKey) {
        self.project_chats.unsaved.forget(key);
        // Nobody works in it.
        if store.get(PROJECT_CHAT).is_ok()
            && let Err(err) = store.remove(PROJECT_CHAT, true)
        {
            tell(key, &err);
        }
    }

    /// Changes the AI of the project's chat, which is the orchestrator's.
    pub(crate) fn change_project_chat_ai(&self, choice: ModelChoice) -> Result<(), RpcError> {
        self.models
            .choose(ModelUse::Orchestrator, Some(choice))
            .map_err(err_code(AGENT_ERROR))
    }
}

fn new_chat(choice: ModelChoice) -> Chat {
    Chat {
        title: Some(TITLE.to_owned()),
        ..empty_chat(PROJECT_CHAT, choice)
    }
}

/// The chat `id`, that nobody wrote in yet.
pub(crate) fn empty_chat(id: &str, choice: ModelChoice) -> Chat {
    Chat {
        id: id.to_owned(),
        backend: choice.agent,
        session_id: String::new(),
        title: None,
        last_used: now(),
        remade: false,
        reviewed: None,
        reviewed_test: false,
        model: choice.model,
        unread: true,
        why_unread: WhyUnread::default(),
        memory: 0,
        works_for: WorksFor::default(),
        plan_task: None,
        talk: Talk::default(),
        opened: None,
    }
}

fn project_key_of(root: &Path) -> Result<ChatKey, RpcError> {
    ChatKey::new(root, PROJECT_CHAT).map_err(err_code(CHAT_ERROR))
}

pub(crate) fn no_agent() -> RpcError {
    (AGENT_ERROR, NO_AGENT.to_owned())
}

fn tell(key: &ChatKey, err: &impl std::fmt::Display) {
    eprintln!("ruvi-harnessd: the project's chat `{}`: {err}", key.id());
}

#[cfg(test)]
#[path = "supervisor_project_chat_tests.rs"]
mod tests;
