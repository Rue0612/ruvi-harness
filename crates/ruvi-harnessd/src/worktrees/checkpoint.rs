//! Commits of an agent's work, made by the daemon.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::agent_git::INDEX_FILE;
use super::leftovers::LOCK_SUFFIX;
use super::photo::copy_with_time;
use super::{AgentWorktree, Identity, WorktreeError, WorktreeStore, changes, closed};
use crate::file_lock::FileLock;
use crate::git::Git;

/// File in a worktree's git directory while a merge is not finished.
pub(super) const MERGE_FILE: &str = "MERGE_HEAD";
const MERGING: &str =
    "a merge is not finished in the agent's worktree: finish it there or use `git merge --abort`";
const NO_MESSAGE: &str = "a checkpoint needs a message";
/// Longest a checkpoint waits for another one of the same agent.
const LONGEST_CHECKPOINT: Duration = Duration::from_secs(30);

impl WorktreeStore {
    /// Commits everything in the worktree `id` (new, changed and deleted
    /// files) to its branch as `identity`. Answers the short id of the new
    /// commit, or `None` when there was nothing to commit.
    pub fn checkpoint(
        &self,
        id: &str,
        message: &str,
        identity: &Identity,
    ) -> Result<Option<String>, WorktreeError> {
        if message.trim().is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, NO_MESSAGE).into());
        }
        let worktree = self.get(id)?;
        let git = self.worktree_git(&worktree)?;
        // One at a time, in any process: another one can add a repository
        // inside the worktree, which this one would then look into.
        let record = self.git_dir_of(&worktree)?;
        let _only = FileLock::wait(File::open(&record)?, LONGEST_CHECKPOINT)
            .map_err(|err| io::Error::other(format!("another checkpoint of `{id}`: {err}")))?;
        // It has two parents, which only Git's own commit brings together.
        if record.join(MERGE_FILE).exists() {
            return Err(io::Error::other(MERGING).into());
        }
        let old = git.run(&["rev-parse", "HEAD"])?;
        // It can be one made by hand.
        self.keep(&worktree.branch, &old)?;
        if !changes::changes(&git, &worktree.path)?.dirty {
            return Ok(None);
        }
        let next = NextIndex::of(&record)?;
        let staged = Git::with_index(&record, &worktree.path, &next.next);
        let Some(new) = self.commit_all(&worktree, &staged, &old, message, identity)? else {
            next.put()?;
            return Ok(None);
        };
        let reason = format!("commit: {message}");
        let update = ["update-ref", "-m", &reason, "HEAD", &new, &old];
        git.run_with_env(&update, &identity.env())?;
        next.put()?;
        Ok(Some(git.run(&["rev-parse", "--short", &new])?))
    }

    /// Commits all files of `worktree` on top of `old`, on no branch yet, and
    /// keeps the commit whole. Answers none when they are those of `old`. `git`
    /// uses the index of the next commit.
    fn commit_all(
        &self,
        worktree: &AgentWorktree,
        git: &Git,
        old: &str,
        message: &str,
        identity: &Identity,
    ) -> Result<Option<String>, WorktreeError> {
        closed::reading_all(&worktree.path, || {
            // Read each time: once `add` took a repository inside the worktree,
            // the next one would look into it.
            let changes = changes::changes(git, &worktree.path)?;
            let mut add = vec!["add", "--all", "--", "."];
            add.extend(changes.excludes.iter().map(String::as_str));
            Ok(git.run_with_warnings(&add)?)
        })?;
        // Not `git commit`: with nothing to commit, it looks into repositories
        // inside the worktree.
        let tree = git.run(&["write-tree"])?;
        if tree == git.run(&["rev-parse", &format!("{old}^{{tree}}")])? {
            return Ok(None);
        }
        let commit = ["commit-tree", "-p", old, "-m", message, &tree];
        let new = git.run_with_env(&commit, &identity.env())?;
        self.keep(&worktree.branch, &new)?;
        Ok(Some(new))
    }
}

/// The index of the next commit, a copy next to the worktree's own. Git leaves
/// out of a commit's objects what the project has, and the project may delete
/// it. The worktree's own index names such a file only when a commit has it
/// whole: a checkpoint can stop anywhere, and the next one starts from there.
///
/// It is git's own lock on the index too, so nobody else changes that meanwhile.
/// A stopped one goes as any lock does ([`super::leftovers`]).
struct NextIndex {
    own: PathBuf,
    next: PathBuf,
}

impl NextIndex {
    /// Copies the index in `record`.
    fn of(record: &Path) -> io::Result<Self> {
        let own = record.join(INDEX_FILE);
        let next = record.join(format!("{INDEX_FILE}{LOCK_SUFFIX}"));
        File::create_new(&next).map_err(|err| {
            io::Error::other(format!("another git uses `{}`: {err}", next.display()))
        })?;
        let copy = Self { own, next };
        copy_with_time(&copy.own, &copy.next)?;
        Ok(copy)
    }

    /// Makes it the worktree's own.
    fn put(self) -> io::Result<()> {
        fs::rename(&self.next, &self.own)
    }
}

impl Drop for NextIndex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.next);
        // Of a git that was killed while it wrote the copy.
        let mut lock = self.next.clone().into_os_string();
        lock.push(LOCK_SUFFIX);
        let _ = fs::remove_file(lock);
    }
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;
