//! `chat/*` JSON-RPC handlers on [`Supervisor`]: the chats kept on disk
//! (harness decision `0024`). `chat/continue` is in `supervisor_start`.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::AgentSlot;
use crate::chats::messages::Block;
use crate::chats::sent::SentCode;
use crate::chats::{ChatError, ChatKey, DAY, WorksFor, now};
use crate::explain::forget_unused;
use crate::git_reader::ObjectId;
use crate::supervisor::{
    CHAT_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND, RpcError, RpcResult, Supervisor, WORKTREE_ERROR,
    err_code, parse_params,
};
use crate::supervisor_agent::AgentIdParams;
use crate::supervisor_project_chat::is_project_chat;
use crate::supervisor_stats::forget_old_logs;
use crate::worktrees::{WORKTREES_DIR, WorktreeStore, project_key};

/// How every method here starts.
pub(crate) const CHAT_METHODS: &str = "chat/";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatListParams {
    pub(crate) repo_path: PathBuf,
}

#[derive(Deserialize)]
struct ChatSaveParams {
    #[serde(flatten)]
    chat: AgentIdParams,
    blocks: Vec<Block>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatReviewedParams {
    #[serde(flatten)]
    chat: AgentIdParams,
    head: String,
    /// The accepted code that went to a pull request, all of the chat's.
    /// Without it what is kept stays.
    #[serde(default)]
    pull_request: Option<SentCode>,
}

#[derive(Deserialize)]
struct ChatReadParams {
    #[serde(flatten)]
    chat: AgentIdParams,
    /// Byte offset where the page starts: the `next` of the one before.
    #[serde(default)]
    from: usize,
    /// File revision token returned by the previous page.
    #[serde(default)]
    revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatDeleteParams {
    #[serde(flatten)]
    chat: AgentIdParams,
    /// Stop the chat's running agent before deleting the chat.
    #[serde(default)]
    stop_if_running: bool,
}

impl Supervisor {
    pub(crate) fn dispatch_chat(&self, method: &str, params: Value) -> RpcResult {
        match method {
            "chat/reviewed" => self.handle_chat_reviewed(params),
            "chat/save" => self.handle_chat_save(params),
            "chat/list" => self.handle_chat_list(params),
            "chat/waiting" => self.handle_chat_waiting(params),
            "chat/read" => self.handle_chat_read(params),
            "chat/place" => self.handle_chat_place(params),
            "chat/delete" => self.handle_chat_delete(params),
            "chat/continue" => self.handle_chat_continue(params),
            "chat/start_over" => self.handle_chat_start_over(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    pub(crate) fn chat_root(&self, repo_path: &std::path::Path) -> Result<PathBuf, RpcError> {
        if let Some(root) = self.repo_cache.get(repo_path) {
            return Ok(root);
        }
        #[cfg(test)]
        self.repo_cache.record_open();
        match WorktreeStore::open(repo_path, self.collective.data_dir()) {
            Ok(store) => {
                self.repo_cache.insert(repo_path, &store);
                Ok(store.repo_root().to_path_buf())
            }
            Err(err) => {
                self.repo_cache.evict(repo_path);
                Err(err_code(WORKTREE_ERROR)(err))
            }
        }
    }

    pub(crate) fn chat_key(&self, params: &AgentIdParams) -> Result<ChatKey, RpcError> {
        let root = self.chat_root(&params.repo_path)?;
        ChatKey::new(&root, &params.id).map_err(err_code(CHAT_ERROR))
    }

    /// Keeps blocks a chat's tab showed. `saved` is `false` when the chat is
    /// gone, which is no problem: it was deleted.
    fn handle_chat_save(&self, params: Value) -> RpcResult {
        let req: ChatSaveParams = parse_params(params)?;
        let key = self.chat_key(&req.chat)?;
        let saved = self.save_blocks(&key, req.blocks);
        Ok(json!({ "saved": saved.map_err(err_code(CHAT_ERROR))? }))
    }

    /// Keeps `blocks` of the chat, on the disk unless its text must not be
    /// there. `false` when the chat is gone.
    pub(crate) fn save_blocks(
        &self,
        key: &ChatKey,
        mut blocks: Vec<Block>,
    ) -> Result<bool, ChatError> {
        let in_memory = self.is_only_in_memory(key);
        if in_memory || is_project_chat(key.id()) {
            let now = now();
            for block in &mut blocks {
                block.at = Some(now);
            }
        }
        if in_memory {
            self.project_chats.unsaved.save(key, blocks);
            return Ok(true);
        }
        self.chats.save(key, &blocks)
    }

    /// Whether the chat holds messages of the project's chat that must not
    /// go to the disk: it is that chat, or an agent has one of them.
    fn is_only_in_memory(&self, key: &ChatKey) -> bool {
        let has_some = is_project_chat(key.id()) || self.project_chats.agents.has(key);
        has_some && self.keeps_project_chat_in_memory()
    }

    /// Keeps the commit the user's reviews of the agent's work got to.
    fn handle_chat_reviewed(&self, params: Value) -> RpcResult {
        let req: ChatReviewedParams = parse_params(params)?;
        let head =
            ObjectId::parse(&req.head).map_err(|err| (INVALID_PARAMS, format!("head: {err}")))?;
        let store = WorktreeStore::open(&req.chat.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let test = self.shows_test(&store, &req.chat.id, head.as_str());
        // A review can start at a commit that is on no branch, made of the
        // agent's work, accepted code and a judging test. Git deletes those in time.
        let head = store
            .review_range(&req.chat.id)
            .and_then(|range| store.on_the_way(head.as_str(), &range.tip))
            .unwrap_or_else(|_| head.as_str().to_owned());
        let key = ChatKey::new(store.repo_root(), &req.chat.id).map_err(err_code(CHAT_ERROR))?;
        // First: work counts as reviewed only once it is known where it went.
        if let Some(sent) = &req.pull_request {
            self.chats
                .keep_sent(&key, sent)
                .map_err(err_code(CHAT_ERROR))?;
        }
        self.chats
            .change(&key, |chat| {
                chat.reviewed = Some(head);
                chat.reviewed_test = test;
            })
            .map_err(err_code(CHAT_ERROR))?;
        self.opened_was_reviewed(store.repo_root(), &key);
        Ok(json!({}))
    }

    /// The project's chats, the one used last first.
    fn handle_chat_list(&self, params: Value) -> RpcResult {
        let req: ChatListParams = parse_params(params)?;
        let root = self.chat_root(&req.repo_path)?;
        let chats = self.chats.list(&root).map_err(err_code(CHAT_ERROR))?;
        let listed = chats.into_iter().map(|chat| {
            json!({
                "id": chat.id,
                "backend": chat.backend,
                "model": chat.model,
                "title": chat.title,
                "lastUsed": chat.last_used,
                "planTask": chat.plan_task,
                "running": self.is_running(&root, &chat.id),
            })
        });
        Ok(json!({ "chats": listed.collect::<Vec<_>>() }))
    }

    /// The directory a chat opens on: its agent's worktree. When that is gone,
    /// an empty one in its place, where the agent gets a new one once it goes
    /// on. So a chat can be read without its agent.
    fn handle_chat_place(&self, params: Value) -> RpcResult {
        let req: AgentIdParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let key = ChatKey::new(store.repo_root(), &req.id).map_err(err_code(CHAT_ERROR))?;
        if !store.get(&req.id).is_ok_and(|worktree| !worktree.missing) {
            self.chats.load(&key).map_err(err_code(CHAT_ERROR))?;
        }
        let place = store.place_of(&req.id).map_err(err_code(WORKTREE_ERROR))?;
        Ok(json!({ "worktree": place }))
    }

    fn handle_chat_read(&self, params: Value) -> RpcResult {
        let req: ChatReadParams = parse_params(params)?;
        let key = self.chat_key(&req.chat)?;
        if self.is_only_in_memory(&key) {
            return Ok(json!(self.project_chats.unsaved.read(&key, req.from)));
        }
        let page = self
            .chats
            .read_page(&key, req.from, req.revision)
            .map_err(err_code(CHAT_ERROR))?;
        Ok(json!(page))
    }

    fn handle_chat_delete(&self, params: Value) -> RpcResult {
        let req: ChatDeleteParams = parse_params(params)?;
        let root = self.chat_root(&req.chat.repo_path)?;
        let key = ChatKey::new(&root, &req.chat.id).map_err(err_code(CHAT_ERROR))?;
        self.chats.load(&key).map_err(err_code(CHAT_ERROR))?;
        if req.stop_if_running && is_project_chat(&req.chat.id) {
            self.stop_project_answer(&key);
        }
        let stopped = req.stop_if_running && self.close_agent(&root, &req.chat.id).is_some();
        let hold = self.chats.hold(&key).map_err(err_code(CHAT_ERROR))?;
        match self.chats.load(&key) {
            Ok(_) => self.chats.delete(&hold).map_err(err_code(CHAT_ERROR))?,
            // `close_agent` calls `tidy_chat`, which removes the chat immediately
            // when `saved_chats_days == 0`.
            Err(ChatError::NotFound(_)) if stopped => {}
            Err(err) => return Err(err_code(CHAT_ERROR)(err)),
        }
        if self.requests.forget(&root, &req.chat.id) {
            self.agents.changes().tell();
        }
        if is_project_chat(&req.chat.id) {
            let store = WorktreeStore::open(&root, self.collective.data_dir())
                .map_err(err_code(WORKTREE_ERROR))?;
            self.forget_project_chat(&store, &key);
        }
        self.forget_opened(&key);
        // Only an empty one goes: what `chat/place` made and no agent used.
        let _ = std::fs::remove_dir(self.place_of_chat(&root, &req.chat.id));
        Ok(json!({ "deleted": req.chat.id }))
    }

    /// Whether an agent of the chat `id` runs.
    fn is_running(&self, root: &Path, id: &str) -> bool {
        let answers = |key| self.project_chats.is_answering(&key);
        self.agents.get(root, id).is_some() || ChatKey::new(root, id).is_ok_and(answers)
    }

    fn place_of_chat(&self, root: &Path, id: &str) -> PathBuf {
        let worktrees = self.collective.data_dir().join(WORKTREES_DIR);
        worktrees.join(project_key(root)).join(id)
    }

    /// A turn starts in the agent's chat, so its time starts again and the
    /// agent hears that its files may have changed.
    pub(crate) fn chat_goes_on(&self, slot: &AgentSlot) {
        let title = slot.activity.doing().task;
        let kept = self.chats.change(&slot.chat, |chat| {
            chat.title = chat.title.take().or(title);
            chat.last_used = now();
            (chat.remade, chat.unread) = (false, false);
            self.project_chats.agents.learn(&slot.info.repo_root, chat);
        });
        if let Err(err) = kept {
            eprintln!("ruvi-harnessd: chat `{}`: {err}", slot.chat.id());
        }
        self.start_capsule(slot);
    }

    /// Notes that the agent of `key` does a task of a team.
    pub(crate) fn mark_team(&self, key: &ChatKey) {
        if let Err(err) = self
            .chats
            .change(key, |chat| chat.works_for = WorksFor::Team)
        {
            eprintln!("ruvi-harnessd: chat `{}`: {err}", key.id());
        }
    }

    /// Ends the agent of `slot` when it is a team's and its team doesn't use
    /// it, or when the project's chat opened it, so talking to it or
    /// reviewing its work holds no place. Its chat starts it again, which
    /// takes a saved chat. One cut off by the egress kill-switch stays
    /// refused.
    pub(crate) fn close_if_idle(&self, slot: &AgentSlot) {
        let info = &slot.info;
        let team = self
            .chats
            .load(&slot.chat)
            .is_ok_and(|chat| chat.works_for == WorksFor::Team);
        let agents = &self.project_chats.agents;
        // An answer that comes meanwhile finds it either open or closed.
        let _closing = agents.has(&slot.chat).then(|| agents.closing());
        let rests = agents.has(&slot.chat) && !agents.has_news(&slot.chat);
        let opened = self.config.saved_chats_days > 0 && rests;
        let rests = opened || team && !self.goals.at_work(&info.repo_root, &info.id);
        if rests && !slot.proxy_killed() {
            self.close_agent(&info.repo_root, &info.id);
        }
    }

    /// Deletes a chat that is not to be kept now that its agent ended.
    pub(crate) fn tidy_chat(&self, key: &ChatKey) {
        let awaited = |key: &_| self.goals.await_chat(key);
        let days = self.config.saved_chats_days;
        if let Err(err) = self.chats.tidy(key, days, awaited) {
            eprintln!("ruvi-harnessd: chat `{}` is not deleted: {err}", key.id());
        }
        self.forget_deleted_opened();
    }

    /// Deletes the chats and the explanations of every project that were not
    /// used for `saved_chats_days`.
    pub fn tidy_chats(&self) {
        let awaited = |key: &_| self.goals.await_chat(key);
        let days = self.config.saved_chats_days;
        if let Err(err) = self.chats.tidy_all(days, awaited) {
            eprintln!("ruvi-harnessd: old chats are not deleted: {err}");
        }
        self.tidy_project_chats();
        self.forget_deleted_opened();
        forget_unused(self.collective.data_dir(), DAY * days);
        forget_old_logs(self.collective.data_dir(), DAY * days);
    }
}

#[cfg(test)]
#[path = "supervisor_chats_tests.rs"]
mod tests;
