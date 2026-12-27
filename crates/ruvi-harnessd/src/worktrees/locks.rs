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
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use crate::file_lock::{FileLock, FileLockError};
use crate::git::GitError;

use super::{AgentWorktree, WorktreeError, WorktreeStore, is_agent_id};

/// The reason of Git's lock on the worktree of a running agent.
pub const AGENT_LOCK_REASON: &str = "ruvi-harness: an agent works here";
/// How the reason starts that older versions wrote, before the number of
/// their process.
const OLD_LOCK_PREFIX: &str = "ruvi-harness:pid:";

/// What Git says when somebody else locked it first.
const ALREADY_LOCKED: &str = "already locked";
/// What the owner needs to open a directory and remove what is in it.
pub(super) const OWNER_RIGHTS: u32 = 0o700;
/// Longest a lock is waited for. What an agent started may have it for a
/// moment more, until the end of the agent reaches it.
const LONGEST_WAIT: Duration = Duration::from_secs(1);

/// The locks on the worktree of a running agent. Dropping it unlocks.
#[derive(Debug)]
pub struct AgentLock {
    /// The one this made in Git: a lock of the user, or of an older version,
    /// stays.
    in_git: Option<(WorktreeStore, AgentWorktree)>,
    /// Goes after the lock in Git, which is then never taken for one that a
    /// crash left.
    _dir: FileLock,
}

impl Drop for AgentLock {
    fn drop(&mut self) {
        if let Some((store, worktree)) = &self.in_git
            && let Err(err) = store.unlock_entry(worktree)
        {
            eprintln!(
                "ruvi-harnessd: the worktree of `{}` stays locked: {err}",
                worktree.id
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

/// Outside tests, how a directory is locked.
fn take(dir: File) -> Result<FileLock, FileLockError> {
    FileLock::wait(dir, LONGEST_WAIT)
}

/// Locks the directory of `worktree`. `None` when it is gone.
fn lock_dir(
    worktree: &AgentWorktree,
    take: impl FnOnce(File) -> Result<FileLock, FileLockError>,
) -> Result<Option<FileLock>, WorktreeError> {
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

/// Keeps agents from starting in `worktree`, until it is dropped. `None` when
/// its directory is gone. Fails when one runs there, or when that can't be
/// known.
pub(super) fn keep_unused(worktree: &AgentWorktree) -> Result<Option<FileLock>, WorktreeError> {
    lock_dir(worktree, take)
}

impl WorktreeStore {
    /// Locks the worktree of the agent `id` while it runs. A lock in Git of
    /// the user, or of an older version, stays beside it.
    pub fn lock_for_agent(&self, id: &str) -> Result<AgentLock, WorktreeError> {
        self.lock_for_agent_with(id, take)
    }

    fn lock_for_agent_with(
        &self,
        id: &str,
        take: impl FnOnce(File) -> Result<FileLock, FileLockError>,
    ) -> Result<AgentLock, WorktreeError> {
        self.open_up(id)?;
        let dir = lock_dir(&self.get(id)?, take)?;
        let dir = dir.ok_or_else(|| WorktreeError::Gone(id.to_owned()))?;
        // Looked at only now: the lock of another agent goes until then.
        let worktree = self.get(id)?;
        let is_ours = match worktree.locked_reason.as_deref() {
            None => {
                self.lock_entry(&worktree)?;
                true
            }
            // One that a crash left does as well as a new one.
            Some(reason) => reason == AGENT_LOCK_REASON,
        };
        Ok(AgentLock {
            in_git: is_ours.then(|| (self.clone(), worktree)),
            _dir: dir,
        })
    }

    /// Gives the owner its rights on the directory of the worktree `id` back,
    /// before Git looks at it. The agent can take them away, and then Git
    /// takes the worktree for one that is gone, with all its work.
    fn open_up(&self, id: &str) -> Result<(), WorktreeError> {
        if !is_agent_id(id) {
            return Ok(());
        }
        let path = self.base.join(id);
        let Ok(found) = fs::symlink_metadata(&path) else {
            return Ok(());
        };
        let mut rights = found.permissions();
        if found.is_dir() && rights.mode() & OWNER_RIGHTS != OWNER_RIGHTS {
            rights.set_mode(rights.mode() | OWNER_RIGHTS);
            fs::set_permissions(&path, rights)?;
        }
        Ok(())
    }

    fn lock_entry(&self, worktree: &AgentWorktree) -> Result<(), WorktreeError> {
        let path = worktree.path.to_string_lossy();
        let lock = ["worktree", "lock", "--reason", AGENT_LOCK_REASON, "--"];
        // Without a translation, for `ALREADY_LOCKED`.
        let locked = self
            .repo()
            .run_with_env(&[&lock[..], &[&path]].concat(), &[("LC_ALL", "C")]);
        locked.inspect_err(|err| self.unlock_half_made(worktree, err))?;
        Ok(())
    }

    /// Takes away what a `git worktree lock` that failed with `err` leaves on
    /// a full disk: a lock without its reason, which would count as one of
    /// the user.
    fn unlock_half_made(&self, worktree: &AgentWorktree, err: &GitError) {
        let is_other = err.to_string().contains(ALREADY_LOCKED);
        if !is_other
            && let Ok(now) = self.get(&worktree.id)
            && now.locked_reason.as_deref() == Some("")
        {
            let _ = self.unlock_entry(worktree);
        }
    }

    /// Unlocks the worktree `id` if a crash left it locked, and gives the owner
    /// its rights back. Comes before anything else looks at it. Fails when an
    /// agent runs there, or when that can't be known.
    pub fn unlock_left(&self, id: &str) -> Result<(), WorktreeError> {
        self.unlock_left_with(id, take)
    }

    fn unlock_left_with(
        &self,
        id: &str,
        take: impl FnOnce(File) -> Result<FileLock, FileLockError>,
    ) -> Result<(), WorktreeError> {
        self.open_up(id)?;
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
