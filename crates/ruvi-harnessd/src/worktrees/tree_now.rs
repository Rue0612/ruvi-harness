//! The files of an agent as they are now, without creating a Git tree.

use std::path::Path;

use ruvi_harness_sandbox::{PROTECTED_WORKTREE_FILES, is_mount_placeholder};

use super::closed::run_reading_all;
use super::{WorktreeError, WorktreeStore};
use crate::git::Git;

/// What the files of an agent are now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    /// The id of `HEAD`'s tree when the worktree has no uncommitted changes, or
    /// `None` when the worktree is dirty.
    pub tree: Option<String>,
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

    /// The files of agent `id` now, against the tree `base`. Read-only: the
    /// worktree, its index, its branch, and Git object storage stay untouched.
    ///
    /// # Errors
    /// When the worktree is gone or git fails.
    pub fn work_since(&self, id: &str, base: &str) -> Result<Work, WorktreeError> {
        let worktree = self.get(id)?;
        let git = self.worktree_git(&worktree)?;
        let tracked = diff_paths(&git, &worktree.path, base)?;
        let untracked = untracked_paths(&git, &worktree.path)?;
        let untracked = self.private()?.split(untracked)?.work;
        let tree = if untracked.is_empty() {
            let head_tree = git.run(&["rev-parse", "--verify", "HEAD^{tree}"])?;
            let clean = if head_tree == base {
                tracked.is_empty()
            } else {
                diff_paths(&git, &worktree.path, "HEAD")?.is_empty()
            };
            clean.then_some(head_tree)
        } else {
            None
        };
        let mut changed = tracked;
        changed.extend(untracked);
        changed.sort_unstable();
        changed.dedup();
        Ok(Work { tree, changed })
    }
}

/// Tracked paths in the worktree at `root` that differ from `target`.
fn diff_paths(git: &Git, root: &Path, target: &str) -> Result<Vec<String>, WorktreeError> {
    let args = [
        "diff",
        "--name-only",
        "-z",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=all",
        "--end-of-options",
        target,
        "--",
    ];
    let listed = run_reading_all(git, root, &args)?;
    Ok(split_nul(&listed))
}

/// Untracked, non-ignored paths in the worktree at `root`, excluding sandbox
/// mount placeholders.
pub(super) fn untracked_paths(git: &Git, root: &Path) -> Result<Vec<String>, WorktreeError> {
    let args = ["ls-files", "--others", "--exclude-standard", "-z"];
    let listed = run_reading_all(git, root, &args)?;
    Ok(split_nul(&listed)
        .into_iter()
        .filter(|path| {
            !(PROTECTED_WORKTREE_FILES.contains(&path.as_str())
                && is_mount_placeholder(&root.join(path)))
        })
        .collect())
}

/// Splits NUL-delimited Git path output into owned strings.
pub(super) fn split_nul(listed: &[u8]) -> Vec<String> {
    listed
        .split(|&byte| byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}

#[cfg(test)]
#[path = "tree_now_tests.rs"]
mod tests;
