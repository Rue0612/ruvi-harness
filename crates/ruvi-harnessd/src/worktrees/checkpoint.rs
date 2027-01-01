//! Commits of an agent's work, made by the daemon.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::agent_git::INDEX_FILE;
use super::leftovers::LOCK_SUFFIX;
use super::photo::copy_with_time;
use super::private::Private;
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
/// The index of the next commit, in the worktree's record.
const NEXT_INDEX_FILE: &str = "index.next";

/// Waits until no checkpoint works in the worktree of `record`, in any process,
/// and keeps the next one out.
pub(super) fn alone(record: &Path) -> io::Result<FileLock> {
    FileLock::wait(File::open(record)?, LONGEST_CHECKPOINT)
        .map_err(|err| io::Error::other(format!("a checkpoint in `{}`: {err}", record.display())))
}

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
        let _only = alone(&record)?;
        // It has two parents, which only Git's own commit brings together.
        if record.join(MERGE_FILE).exists() {
            return Err(io::Error::other(MERGING).into());
        }
        let old = git.run(&["rev-parse", "HEAD"])?;
        // It can be one made by hand.
        self.keep(&worktree.branch, &old)?;
        if !changes::changes(&git, &worktree.path, &self.private()?)?.dirty {
            return Ok(None);
        }
        let next = NextIndex::of(&record, &worktree.path, &old)?;
        let Some(new) = self.commit_all(&worktree, &next, &old, message, identity)? else {
            next.put()?;
            return Ok(None);
        };
        next.put()?;
        let reason = format!("commit: {message}");
        let update = ["update-ref", "-m", &reason, "HEAD", &new, &old];
        git.run_with_env(&update, &identity.env())?;
        Ok(Some(git.run(&["rev-parse", "--short", &new])?))
    }

    /// Commits all files of `worktree` on top of `old`, on no branch yet, and
    /// keeps the commit whole. Answers none when they are those of `old`.
    fn commit_all(
        &self,
        worktree: &AgentWorktree,
        next: &NextIndex,
        old: &str,
        message: &str,
        identity: &Identity,
    ) -> Result<Option<String>, WorktreeError> {
        let git = &next.git;
        let tree = next.tree_of_all(worktree, &self.private()?)?;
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
/// Git's own lock on the index is held meanwhile, so nobody else changes that.
/// The copy is not the lock itself: people delete a lock that is in their way,
/// and git takes an index that is gone for an empty one.
pub(super) struct NextIndex {
    /// Works in the worktree with the copy.
    pub(super) git: Git,
    own: PathBuf,
    next: PathBuf,
    lock: PathBuf,
    held: File,
}

impl NextIndex {
    /// Copies the index in `record`, of the worktree at `path`. One that is gone
    /// starts from the files of `old`, or `add` would leave out those that are
    /// ignored now.
    pub(super) fn of(record: &Path, path: &Path, old: &str) -> Result<Self, WorktreeError> {
        let lock = record.join(format!("{INDEX_FILE}{LOCK_SUFFIX}"));
        let held = File::create_new(&lock).map_err(|err| {
            io::Error::other(format!("another git uses `{}`: {err}", lock.display()))
        })?;
        let next = record.join(NEXT_INDEX_FILE);
        let copy = Self {
            git: Git::with_index(record, path, &next),
            own: record.join(INDEX_FILE),
            next,
            lock,
            held,
        };
        // Of a checkpoint that was stopped.
        copy.clear()?;
        match copy_with_time(&copy.own, &copy.next) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                copy.git.run(&["read-tree", old])?;
            }
            copied => copied?,
        }
        Ok(copy)
    }

    /// Puts all files of `worktree` in the copy but the `private` ones, and
    /// writes its tree.
    pub(super) fn tree_of_all(
        &self,
        worktree: &AgentWorktree,
        private: &Private,
    ) -> Result<String, WorktreeError> {
        closed::reading_all(&worktree.path, || {
            // Read each time: once `add` took a repository inside the worktree,
            // the next one would look into it.
            let changes = changes::changes(&self.git, &worktree.path, private)?;
            let mut add = vec!["add", "--all", "--", "."];
            add.extend(changes.excludes.iter().map(String::as_str));
            self.check()?;
            Ok(self.git.run_with_warnings(&add)?)
        })?;
        private.check_added(&self.git)?;
        // Not `git commit`: with nothing to commit, it looks into repositories
        // inside the worktree.
        self.tree()
    }

    /// Writes the tree of the copy.
    fn tree(&self) -> Result<String, WorktreeError> {
        self.check()?;
        Ok(self.git.run(&["write-tree"])?)
    }

    /// Fails when the copy is gone.
    fn check(&self) -> io::Result<()> {
        fs::symlink_metadata(&self.next).map(drop)
    }

    /// Fails when somebody deleted the lock.
    fn check_lock(&self) -> io::Result<()> {
        let held = self.held.metadata()?;
        match fs::symlink_metadata(&self.lock) {
            Ok(found) if (found.dev(), found.ino()) == (held.dev(), held.ino()) => Ok(()),
            _ => Err(io::Error::other(format!(
                "`{}` was deleted during a checkpoint",
                self.lock.display()
            ))),
        }
    }

    /// Makes it the worktree's own. The commit has to be whole by now, and the
    /// branch moves after this: `add` leaves out a file that the commit has and
    /// the index has not, when it is ignored meanwhile.
    pub(super) fn put(&self) -> io::Result<()> {
        self.check_lock()?;
        fs::rename(&self.next, &self.own)
    }

    /// Deletes the copy, and the lock on it of a git that was killed.
    fn clear(&self) -> io::Result<()> {
        let mut lock = self.next.clone().into_os_string();
        lock.push(LOCK_SUFFIX);
        for file in [self.next.as_path(), Path::new(&lock)] {
            match fs::remove_file(file) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
        Ok(())
    }
}

impl Drop for NextIndex {
    fn drop(&mut self) {
        let _ = self.clear();
        // Another git can have it by now.
        if self.check_lock().is_ok() {
            let _ = fs::remove_file(&self.lock);
        }
    }
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;
