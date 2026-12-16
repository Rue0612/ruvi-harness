//! Uncommitted changes of an agent worktree, leaving out the sandbox's own
//! mount points.
//!
//! While an agent runs, `bwrap` needs an empty file on the host under every
//! absent protected path (CVE-2026-25725). Deleting one would detach the
//! read-only mount in the live sandbox, and a daemon that dies leaves them
//! behind, so they are ignored here instead. `info/exclude` is not used: linked
//! worktrees share it with the user's checkout.

use std::path::Path;

use ruvi_harness_sandbox::{PROTECTED_WORKTREE_FILES, is_mount_placeholder};

use crate::git::{Git, GitError};

/// `git status --porcelain` prefix of an untracked path.
const UNTRACKED_PREFIX: &str = "?? ";

/// What a worktree has to commit.
pub(super) struct Changes {
    /// `true` when something other than a mount point changed.
    pub(super) dirty: bool,
    /// Pathspecs that keep the mount points out of `git add`.
    pub(super) excludes: Vec<String>,
}

/// Reads the changes of the worktree at `root`.
pub(super) fn changes(git: &Git, root: &Path) -> Result<Changes, GitError> {
    // Explicit, so `status.showUntrackedFiles` cannot hide a path from here
    // that `git add --all` would still take.
    let status = git.run(&["status", "--porcelain", "--untracked-files=normal"])?;
    let mut dirty = false;
    let mut excludes = Vec::new();
    for line in status.lines() {
        match line.strip_prefix(UNTRACKED_PREFIX) {
            Some(path)
                if PROTECTED_WORKTREE_FILES.contains(&path)
                    && is_mount_placeholder(&root.join(path)) =>
            {
                excludes.push(format!(":(exclude,top,literal){path}"));
            }
            _ => dirty = true,
        }
    }
    Ok(Changes { dirty, excludes })
}
