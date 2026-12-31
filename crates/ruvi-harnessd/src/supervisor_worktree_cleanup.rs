//! Cleans the worktrees of agents that finished, above
//! `max_finished_worktrees` (decision `0070`).
//!
//! Only what the user already decided on goes: see [`Supervisor::if_finished`].
//! The branch stays whenever it has commits the project does not, so no
//! commit is lost and the chat can go on.

use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::chats::{Chat, ChatKey};
use crate::git_reader::ObjectId;
use crate::lifetime::Kind;
use crate::supervisor::Supervisor;
use crate::supervisor_project_chat::is_project_chat;
use crate::worktrees::{AgentWorktree, WorktreeStore};

impl Supervisor {
    /// Does [`Self::clean_worktrees`] apart, so nobody waits for it, and
    /// removes the builds of their tests.
    pub(crate) fn clean_worktrees_later(&self, store: &WorktreeStore) {
        let (supervisor, store) = (self.clone(), store.clone());
        std::thread::spawn(move || {
            supervisor.clean_worktrees(&store, supervisor.config.max_finished_worktrees);
            supervisor.clean_builds(&store);
            supervisor.tell_disk();
        });
    }

    /// Removes the finished worktrees of `store` used longest ago, until
    /// `kept` are left. Answers the ids of those that went.
    pub(crate) fn clean_worktrees(&self, store: &WorktreeStore, kept: usize) -> Vec<String> {
        let mut finished = self.finished_worktrees(store);
        finished.truncate(finished.len().saturating_sub(kept));
        finished.retain(|id| self.clean_worktree(store, id));
        finished
    }

    /// The ids of the finished worktrees of `store`, the one used longest ago
    /// first.
    pub(crate) fn finished_worktrees(&self, store: &WorktreeStore) -> Vec<String> {
        let worktrees = store.list().unwrap_or_else(|err| {
            eprintln!("ruvi-harnessd: finished worktrees are not cleaned: {err}");
            Vec::new()
        });
        let mut finished = Vec::new();
        for worktree in worktrees {
            if let Some(last_used) = self.if_finished(store, &worktree.id, |_, used| used) {
                finished.push((last_used, worktree.id));
            }
        }
        finished.sort();
        finished.into_iter().map(|(_, id)| id).collect()
    }

    /// Removes the worktree `id` if it is still finished: its agent may have
    /// started since. Answers whether it went.
    pub(crate) fn clean_worktree(&self, store: &WorktreeStore, id: &str) -> bool {
        // The daemon must not end in the middle of a removal.
        let Some(_busy) = self.life.enter(Kind::Quick) else {
            return false;
        };
        let cleaned = self.if_finished(store, id, |worktree, _| store.clean(worktree));
        if let Some(Err(err)) = &cleaned {
            eprintln!("ruvi-harnessd: `{id}` is not cleaned: {err}");
        }
        matches!(cleaned, Some(Ok(())))
    }

    /// Removes the test builds of worktrees that are gone.
    pub(crate) fn clean_builds(&self, store: &WorktreeStore) {
        let Some(_busy) = self.life.enter(Kind::Quick) else {
            return;
        };
        for problem in self.sweep_proofs(store) {
            eprintln!("ruvi-harnessd: test builds are not removed: {problem}");
        }
    }

    /// What `then` says of the worktree `id` and when it was last used, in
    /// seconds of Unix time, if nothing in it still matters: no agent runs or
    /// is about to, no goal needs it, every file is in a commit, and the user
    /// is done with every commit. When any of that is not known, it does not
    /// count. An agent that is asked to start meanwhile waits.
    fn if_finished<T>(
        &self,
        store: &WorktreeStore,
        id: &str,
        then: impl FnOnce(&AgentWorktree, u64) -> T,
    ) -> Option<T> {
        if is_project_chat(id) {
            return None;
        }
        let key = ChatKey::new(store.repo_root(), id).ok()?;
        let alone = self.chats.alone();
        let _hold = alone.hold(&key).ok()?;
        store.unlock_left(id).ok()?;
        let worktree = store.get(id).ok()?;
        if worktree.missing
            || worktree.locked_reason.is_some()
            || self.goals.goal_with(store.repo_root(), id).is_some()
            || store.is_dirty(&worktree).ok()?
        {
            return None;
        }
        let chat = self.chats.load(&key).ok();
        let done = store.is_merged(&worktree) || is_reviewed(store, &worktree, chat.as_ref());
        // Without a chat the user may work in it, and git tells nobody about
        // the files it ignores.
        if !done || (chat.is_none() && store.has_ignored_files(&worktree).ok()?) {
            return None;
        }
        let used = chat.map_or_else(|| changed_at(&worktree.path), |chat| chat.last_used);
        Some(then(&worktree, used))
    }
}

/// Whether the user is done with the reviews of all its commits.
fn is_reviewed(store: &WorktreeStore, worktree: &AgentWorktree, chat: Option<&Chat>) -> bool {
    let reviewed = chat.and_then(|chat| ObjectId::parse(chat.reviewed.as_ref()?).ok());
    reviewed.is_some_and(|reviewed| {
        store
            .has_work_after(reviewed.as_str(), &worktree.branch)
            .is_ok_and(|work| !work)
    })
}

fn changed_at(path: &Path) -> u64 {
    let changed = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok();
    let since = changed.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |since| since.as_secs())
}

#[cfg(test)]
#[path = "supervisor_worktree_cleanup_tests.rs"]
mod tests;
