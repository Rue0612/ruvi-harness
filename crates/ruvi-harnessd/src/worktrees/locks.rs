//! Who has the worktree of an agent (decision `0069`).
//!
//! While an agent runs, the daemon holds the kernel's lock on the worktree's
//! directory. It ends with the daemon, however that ends, and other sandboxes
//! see it too, where a process number would mean nothing. Git's own lock is
//! there beside it, so `git worktree remove` refuses. One that a crash left
//! goes before the worktree is used or removed again. The agent can't end the
//! kernel's lock: only who holds it can.

use std::fs::{self, File};
use std::io;

use crate::file_lock::{FileLock, FileLockError};

use super::{AgentWorktree, WorktreeError, WorktreeStore};

/// The reason of Git's lock on the worktree of a running agent.
pub const AGENT_LOCK_REASON: &str = "ruvi-harness: an agent works here";
/// How the reason starts that older versions wrote, before the number of
/// their process.
const OLD_LOCK_PREFIX: &str = "ruvi-harness:pid:";

/// How a file is locked: [`FileLock::take`], outside tests.
type Take = fn(File) -> Result<FileLock, FileLockError>;

/// The locks on the worktree of a running agent. Dropping it unlocks.
#[derive(Debug)]
pub struct AgentLock {
    store: WorktreeStore,
    worktree: AgentWorktree,
    /// Goes after the lock in Git, which is then never taken for one that a
    /// crash left.
    _dir: FileLock,
}

impl Drop for AgentLock {
    fn drop(&mut self) {
        if let Err(err) = self.store.unlock_entry(&self.worktree) {
            eprintln!(
                "ruvi-harnessd: the worktree of `{}` stays locked: {err}",
                self.worktree.id
            );
        }
    }
}

/// What an error says after "is locked".
pub(super) fn describe(id: &str, reason: &str) -> String {
    if reason.is_empty() {
        String::new()
    } else if reason.starts_with(OLD_LOCK_PREFIX) {
        format!(
            " by an older ruvi-harness; if none runs any more, use `git worktree unlock {id}` in the project"
        )
    } else {
        format!(": {reason}")
    }
}

/// Locks the directory of `worktree`. `None` when it is gone.
fn lock_dir(worktree: &AgentWorktree, take: Take) -> Result<Option<FileLock>, WorktreeError> {
    let unknown = |source| WorktreeError::NoLocks {
        id: worktree.id.clone(),
        source,
    };
    // Looked at first: opening something else there could wait forever.
    match fs::symlink_metadata(&worktree.path) {
        Ok(found) if found.is_dir() => {}
        Ok(_) => return Err(unknown(io::ErrorKind::NotADirectory.into())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(unknown(err)),
    }
    let dir = File::open(&worktree.path).map_err(unknown)?;
    match take(dir) {
        Ok(lock) => Ok(Some(lock)),
        Err(FileLockError::Taken) => Err(WorktreeError::Locked {
            id: worktree.id.clone(),
            reason: AGENT_LOCK_REASON.to_owned(),
        }),
        Err(FileLockError::Io(err)) => Err(unknown(err)),
    }
}

/// Runs `then` while no agent can start in `worktree`. Fails when one runs
/// there, or when that can't be known.
pub(super) fn while_unused<T>(
    worktree: &AgentWorktree,
    then: impl FnOnce() -> Result<T, WorktreeError>,
) -> Result<T, WorktreeError> {
    let _dir = lock_dir(worktree, FileLock::take)?;
    then()
}

impl WorktreeStore {
    /// Locks the worktree of the agent `id` while it runs. `None` when it has
    /// a lock of the user, which protects it too, or of an older version.
    pub fn lock_for_agent(&self, id: &str) -> Result<Option<AgentLock>, WorktreeError> {
        self.lock_for_agent_with(id, FileLock::take)
    }

    fn lock_for_agent_with(
        &self,
        id: &str,
        take: Take,
    ) -> Result<Option<AgentLock>, WorktreeError> {
        let worktree = self.get(id)?;
        let left = match worktree.locked_reason.as_deref() {
            None => false,
            Some(AGENT_LOCK_REASON) => true,
            Some(_) => return Ok(None),
        };
        let dir = lock_dir(&worktree, take)?;
        let dir = dir.ok_or_else(|| WorktreeError::Gone(id.to_owned()))?;
        // One that a crash left does as well as a new one.
        if !left {
            let path = worktree.path.to_string_lossy();
            let lock = ["worktree", "lock", "--reason", AGENT_LOCK_REASON, "--"];
            self.repo().run(&[&lock[..], &[&path]].concat())?;
        }
        Ok(Some(AgentLock {
            store: self.clone(),
            worktree,
            _dir: dir,
        }))
    }

    /// Unlocks the worktree `id` if a crash left it locked. Fails when an
    /// agent runs there, or when that can't be known.
    pub fn unlock_left(&self, id: &str) -> Result<(), WorktreeError> {
        self.unlock_left_with(id, FileLock::take)
    }

    fn unlock_left_with(&self, id: &str, take: Take) -> Result<(), WorktreeError> {
        let Some(worktree) = self.list()?.into_iter().find(|w| w.id == id) else {
            return Ok(());
        };
        let reason = worktree.locked_reason.as_deref().unwrap_or_default();
        let old = reason.starts_with(OLD_LOCK_PREFIX);
        if !old && reason != AGENT_LOCK_REASON {
            return Ok(());
        }
        let dir = lock_dir(&worktree, take)?;
        // Nobody knows who has an old one, but without files there is nothing
        // to keep.
        if old && dir.is_some() {
            return Ok(());
        }
        self.unlock_entry(&worktree)
    }

    fn unlock_entry(&self, worktree: &AgentWorktree) -> Result<(), WorktreeError> {
        let path = worktree.path.to_string_lossy();
        self.repo().run(&["worktree", "unlock", "--", &path])?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "locks_tests.rs"]
mod tests;
