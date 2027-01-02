//! Another agent goes on with a chat that runs (decision `0042`): the same
//! worktree and messages, but nothing of the memory of the agent before it,
//! which may belong to another company.

use std::sync::TryLockError;

use crate::agents::AgentSlot;
use crate::chats::{Chat, ChatKey, WhyUnread};
use crate::models::ModelChoice;
use crate::supervisor::{
    AGENT_ERROR, CHAT_ERROR, INVALID_PARAMS, RESTARTING, RpcError, Supervisor, WORKTREE_ERROR,
    err_code,
};
use crate::worktrees::WorktreeStore;

/// Told to an agent that goes on in a worktree made again.
const FILES_CHANGED: &str = "This conversation goes on after its worktree was removed. The worktree \
was made again from the project, so files may not be as you remember them, and changes that were \
never committed are gone. Read a file again before you rely on what you knew about it.";
pub(crate) const BUSY: &str =
    "a turn is running; wait until it ends or cancel it, and change the agent then";
/// Told when the agent ended, so no other can take its place.
pub(crate) const ENDED: &str = "the agent has ended; go on with its chat first";
const IN_A_TEAM: &str = "this agent does a task of a team, so another agent can't take its place";

impl Supervisor {
    /// What an agent that goes on with `chat` is told before its next turn.
    pub(crate) fn told_first(
        &self,
        chat: &Chat,
        key: &ChatKey,
        store: &WorktreeStore,
    ) -> Result<Option<String>, RpcError> {
        let mut told = Vec::new();
        if chat.unread {
            let secrets = self.project_secrets(store, &chat.id).unwrap_or_default();
            told.extend(
                self.chats
                    .handover(key, chat.why_unread, &secrets)
                    .map_err(err_code(CHAT_ERROR))?,
            );
        }
        if chat.remade {
            told.push(FILES_CHANGED.to_owned());
        }
        Ok((!told.is_empty()).then(|| told.join("\n\n")))
    }

    /// Ends the agent of `slot` and has `choice` go on in its place. When
    /// that fails, the agent there was comes back.
    pub(crate) fn change_agent(
        &self,
        slot: &AgentSlot,
        choice: ModelChoice,
    ) -> Result<(), RpcError> {
        let (root, id) = (slot.info.repo_root.clone(), slot.info.id.clone());
        if self.goals.have_agent(&root, &id) {
            return Err((INVALID_PARAMS, IN_A_TEAM.to_owned()));
        }
        if matches!(slot.backend.try_lock(), Err(TryLockError::WouldBlock)) {
            return Err((INVALID_PARAMS, BUSY.to_owned()));
        }
        let store = WorktreeStore::open(&root, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let before = self.chats.load(&slot.chat).map_err(err_code(CHAT_ERROR))?;
        // Known before anything ends.
        self.agent_config(&choice.agent)?;
        let mut chat = before.clone();
        if choice.agent != chat.backend {
            chat.memory += 1;
        }
        chat.unread = chat.title.is_some();
        chat.why_unread = WhyUnread::TookOver;
        (chat.backend, chat.model) = (choice.agent, choice.model);

        // Its place stays taken, or another project could have it meanwhile.
        let Some(ended) = self.agents.remove(&root, &id) else {
            return Err((INVALID_PARAMS, ENDED.to_owned()));
        };
        ended.stop();
        let lease_id = ended.lease_id;
        let changed = self
            .check_session_budgets()
            .and_then(|()| self.take_place(&store, &chat, lease_id));
        let (code, why) = match changed {
            Ok(()) => return Ok(()),
            Err(err) => err,
        };
        let name = &chat.backend;
        let back = self.take_place(&store, &before, lease_id);
        let then = match back {
            Ok(()) => format!("`{}` goes on", before.backend),
            Err((_, why)) => {
                self.release_lease(lease_id);
                self.tidy_chat(&slot.chat);
                format!("`{}` did not come back: {why}", before.backend)
            }
        };
        // The next daemon can do it.
        let code = if code == RESTARTING {
            code
        } else {
            AGENT_ERROR
        };
        Err((code, format!("`{name}` can't take over: {why}. {then}")))
    }

    /// Starts the agent of `chat` at the place `lease_id`, which stays the
    /// caller's when it fails. The chat is kept only once it runs, and
    /// deletes the memory of any other.
    fn take_place(
        &self,
        store: &WorktreeStore,
        chat: &Chat,
        lease_id: u64,
    ) -> Result<(), RpcError> {
        let key = ChatKey::new(store.repo_root(), &chat.id).map_err(err_code(CHAT_ERROR))?;
        let config = self.agent_config(&chat.backend)?;
        let hold = self.chats.hold(&key).map_err(err_code(CHAT_ERROR))?;
        let (worktree, _) = store
            .get_or_remake(&chat.id, || self.saved_start(store))
            .map_err(err_code(WORKTREE_ERROR))?;
        self.start_again(store, &worktree, &config, lease_id, hold, chat)?;
        if let Err(err) = self.chats.forget_other_memories(&key, chat.memory) {
            eprintln!(
                "ruvi-harnessd: chat `{}` keeps an old memory: {err}",
                key.id()
            );
        }
        Ok(())
    }
}
