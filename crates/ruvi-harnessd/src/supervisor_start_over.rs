//! `chat/start_over`: the provider lost the conversation of a chat, and the
//! user said yes to a new one that is told the chat's messages (decision
//! `0138`).

use std::sync::TryLockError;

use serde_json::{Value, json};

use crate::agents::AgentSlot;
use crate::backend::SessionOpenRequest;
use crate::chats::{Chat, WhyUnread};
use crate::supervisor::{
    AGENT_ERROR, CHAT_ERROR, INVALID_PARAMS, RpcError, RpcResult, Supervisor, WORKTREE_ERROR,
    err_code, parse_params,
};
use crate::supervisor_agent::{AgentIdParams, refuse_ended};
use crate::supervisor_handover::BUSY;
use crate::supervisor_project_chat::is_project_chat;
use crate::worktrees::WorktreeStore;

/// The next conversation of `chat` starts with its messages.
fn forget_lost(chat: &mut Chat) {
    chat.unread = chat.title.is_some();
    chat.why_unread = WhyUnread::Lost;
}

impl Supervisor {
    /// Sends nothing by itself: the next message of the chat does.
    pub(crate) fn handle_chat_start_over(&self, params: Value) -> RpcResult {
        let req: AgentIdParams = parse_params(params)?;
        let key = self.chat_key(&req)?;
        let root = self.repo_root_of(&req.repo_path)?;
        if is_project_chat(&req.id) {
            self.forget_talk(&key);
        } else if let Some(slot) = self.agents.get(&root, &req.id) {
            self.start_over(&slot)?;
        } else {
            let _hold = self.chats.hold(&key).map_err(err_code(CHAT_ERROR))?;
            self.chats
                .change(&key, forget_lost)
                .map_err(err_code(CHAT_ERROR))?;
        }
        Ok(json!({ "id": req.id }))
    }

    /// Opens a new session in the agent of `slot`, which goes on running.
    fn start_over(&self, slot: &AgentSlot) -> Result<(), RpcError> {
        let mut backend = match slot.backend.try_lock() {
            Ok(backend) => backend,
            Err(TryLockError::WouldBlock) => return Err((INVALID_PARAMS, BUSY.to_owned())),
            Err(TryLockError::Poisoned(_)) => {
                return Err((AGENT_ERROR, format!("agent `{}` crashed", slot.info.id)));
            }
        };
        refuse_ended(slot)?;
        let mut chat = self.chats.load(&slot.chat).map_err(err_code(CHAT_ERROR))?;
        forget_lost(&mut chat);
        let store = WorktreeStore::open(&slot.info.repo_root, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let mut told: Vec<String> = self.rules(&store, None)?.into_iter().collect();
        told.extend(self.told_first(&chat, &slot.chat, &store)?);
        let model = slot.model().next.clone();
        let session = backend
            .open_session(&SessionOpenRequest {
                task_id: slot.info.id.clone(),
                cwd: slot.info.worktree.clone(),
                model: model.clone(),
                resume_session_id: None,
                capsule_context: (!told.is_empty()).then(|| told.join("\n\n")),
                mcp_servers: slot.mcp_servers.clone(),
            })
            .map_err(|err| self.turn_error(&slot.info.backend, &err))?;
        let id = session.session_id;
        self.chats
            .change(&slot.chat, |chat| {
                forget_lost(chat);
                chat.session_id.clone_from(&id);
            })
            .map_err(err_code(CHAT_ERROR))?;
        slot.cancel.follow(id);
        slot.model().now = model;
        if let Some(notes) = &slot.notes {
            notes.begin();
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "supervisor_start_over_tests.rs"]
mod tests;
