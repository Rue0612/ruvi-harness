//! The files of an agent as they are now, as a Git tree, without a commit.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use super::agent_git::OBJECTS_DIR;
use super::checkpoint::{NextIndex, alone};
use super::closed::delete;
use super::{WorktreeError, WorktreeStore, changes};
use crate::git::Git;
use crate::git_reader::{ALTERNATES_FILE, alternates_line};

/// Directory in a worktree's record with the objects of one look at its files.
const LOOK_DIR: &str = "objects.look";
/// Directory of [`ALTERNATES_FILE`].
const INFO_DIR: &str = "info";

/// What the files of an agent are now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    /// The id of their tree. Git has the tree itself only once a checkpoint
    /// saved these same files.
    pub tree: String,
    /// The paths that differ from where the work started, in Git's order.
    pub changed: Vec<String>,
}

impl WorktreeStore {
    /// The tree of `commit`.
    ///
    /// # Errors
    /// When git fails.
    pub fn tree_of(&self, commit: &str) -> Result<String, WorktreeError> {
        let tree = format!("{commit}^{{tree}}");
        Ok(self
            .repo()
            .run(&["rev-parse", "--verify", "--end-of-options", &tree])?)
    }

    /// The files of agent `id` now, against the tree `base`. The worktree, its
    /// index and its branch stay as they are, and nothing of the files is kept:
    /// no cleaning would ever remove it from the harness's repository.
    ///
    /// # Errors
    /// When the worktree is gone, a checkpoint takes too long, or git fails.
    pub fn work_since(&self, id: &str, base: &str) -> Result<Work, WorktreeError> {
        let worktree = self.get(id)?;
        let git = self.worktree_git(&worktree)?;
        let record = self.git_dir_of(&worktree)?;
        let _only = alone(&record)?;
        let head = git.run(&["rev-parse", "HEAD"])?;
        if !changes::changes(&git, &worktree.path)?.dirty {
            let tree = self.tree_of(&head)?;
            let changed = paths_between(&self.repo(), base, &tree)?;
            return Ok(Work { tree, changed });
        }
        let look = Look::new(&record, &self.common_dir.join(OBJECTS_DIR))?;
        let mut next = NextIndex::of(&record, &worktree.path, &head)?;
        next.git = next.git.clone().writing_objects_in(&look.0);
        let tree = next.tree_of_all(&worktree)?;
        let changed = paths_between(&next.git, base, &tree)?;
        Ok(Work { tree, changed })
    }
}

/// Objects that are deleted with it.
struct Look(PathBuf);

impl Look {
    /// In `record`, beside the objects in `lender`.
    fn new(record: &Path, lender: &Path) -> io::Result<Self> {
        let dir = record.join(LOOK_DIR);
        // Of a look that was stopped.
        clear(&dir)?;
        ensure_private_dir(&dir)?;
        let look = Self(dir);
        let line = alternates_line(lender).map_err(io::Error::other)?;
        ensure_private_dir(&look.0.join(INFO_DIR))?;
        fs::write(look.0.join(ALTERNATES_FILE), line)?;
        Ok(look)
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        if let Err(err) = clear(&self.0) {
            eprintln!("ruvi-harnessd: `{}`: {err}", self.0.display());
        }
    }
}

fn clear(dir: &Path) -> io::Result<()> {
    match delete(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// The paths that differ between the trees `old` and `new`.
fn paths_between(git: &Git, old: &str, new: &str) -> Result<Vec<String>, WorktreeError> {
    let args = [
        "diff-tree",
        "-r",
        "-z",
        "--name-only",
        "--no-renames",
        old,
        new,
    ];
    let listed = git.run_raw_bytes(&args)?;
    let names = listed.split(|&byte| byte == 0);
    Ok(names
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect())
}

#[cfg(test)]
#[path = "tree_now_tests.rs"]
mod tests;
