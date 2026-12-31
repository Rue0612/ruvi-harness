//! Uncommitted changes of an agent worktree, leaving out the sandbox's own
//! mount points.
//!
//! While an agent runs, bubblewrap needs an empty file on the host under every
//! absent protected path (CVE-2026-25725). Deleting one would detach the
//! read-only mount in the live sandbox, and a daemon that dies leaves them
//! behind, so they are ignored here instead. `info/exclude` is not used: linked
//! worktrees share it with the user's checkout.

use std::io::ErrorKind;
use std::path::Path;

use ruvi_harness_sandbox::{PROTECTED_WORKTREE_FILES, is_mount_placeholder};

use super::WorktreeError;
use super::closed::run_reading_all;
use super::private::Private;
use super::tree_now::untracked_paths;
use crate::git::{Git, GitError};

/// `git status --porcelain` prefix of an untracked path.
const UNTRACKED_PREFIX: &str = "?? ";

/// Start of the `git ls-files --stage` line of a repository inside the
/// worktree (a submodule, or one the agent made).
const NESTED_ENTRY_PREFIX: &str = "160000 ";

/// What a worktree has to commit.
pub(super) struct Changes {
    /// `true` when something other than a mount point changed.
    pub(super) dirty: bool,
    /// Pathspecs that keep the mount points, nested repositories and private
    /// files out of `git add`.
    pub(super) excludes: Vec<String>,
}

/// Reads the changes of the worktree at `root`, where `private` files are none.
pub(super) fn changes(git: &Git, root: &Path, private: &Private) -> Result<Changes, WorktreeError> {
    // Explicit, so `status.showUntrackedFiles` cannot hide a path from here
    // that `git add --all` would still take.
    let args = [
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=all",
    ];
    let status = run_reading_all(git, root, &args)?;
    let status = String::from_utf8_lossy(&status);
    let mut dirty = false;
    let mut excludes: Vec<String> = nested_repositories(git)?
        .iter()
        .map(|p| exclude(p))
        .collect();
    // Git names only the folder of files that are all new.
    let new = if private.is_none() {
        None
    } else {
        Some(private.split(untracked_paths(git, root)?)?)
    };
    if let Some(new) = &new {
        dirty = !new.work.is_empty();
        excludes.extend(new.private.iter().map(|path| exclude(path)));
    }
    for line in status.lines() {
        match line.strip_prefix(UNTRACKED_PREFIX) {
            Some(path)
                if PROTECTED_WORKTREE_FILES.contains(&path)
                    && is_mount_placeholder(&root.join(path)) =>
            {
                excludes.push(exclude(path));
            }
            Some(_) if new.is_some() => {}
            _ => dirty = true,
        }
    }
    Ok(Changes { dirty, excludes })
}

/// The pathspec that leaves out exactly `path`.
pub(super) fn exclude(path: &str) -> String {
    format!(":(exclude,top,literal){path}")
}

/// Every repository inside the worktree that git already tracks. To compare
/// one, git would read its config, which the agent can write, so no command
/// may touch them. The list comes from the index, which the agent can't write.
pub(super) fn nested_repositories(git: &Git) -> Result<Vec<String>, GitError> {
    let entries = git.run_raw_bytes(&["ls-files", "--stage", "-z"])?;
    entries
        .split(|&byte| byte == 0)
        .filter(|entry| entry.starts_with(NESTED_ENTRY_PREFIX.as_bytes()))
        .map(|entry| {
            let entry = std::str::from_utf8(entry).ok();
            let path = entry.and_then(|entry| entry.split_once('\t'));
            path.map(|(_, path)| path.to_owned())
                .ok_or_else(|| GitError::Failed {
                    command: "ls-files".to_owned(),
                    message: "a repository inside the worktree has a name that is not UTF-8"
                        .to_owned(),
                })
        })
        .collect()
}

/// Whether a repository inside the worktree at `root`, that git already tracks,
/// can have files there. They are in no commit, and git never tells of them.
pub(super) fn has_nested_files(git: &Git, root: &Path) -> Result<bool, GitError> {
    let empty = |path: &String| {
        let path = root.join(path);
        match std::fs::symlink_metadata(&path) {
            Ok(found) => {
                found.is_dir()
                    && std::fs::read_dir(path).is_ok_and(|mut files| files.next().is_none())
            }
            Err(err) => err.kind() == ErrorKind::NotFound,
        }
    };
    Ok(!nested_repositories(git)?.iter().all(empty))
}

/// Every path the worktree behind `git` has new or changed, one by one, but
/// the `private` ones.
pub(super) fn paths(
    git: &Git,
    root: &Path,
    private: &Private,
) -> Result<Vec<String>, WorktreeError> {
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--ignore-submodules=all",
    ];
    let status = run_reading_all(git, root, &args)?;
    let paths = status.split(|&byte| byte == 0).filter_map(|entry| {
        // Two letters of state and a space come before each path.
        let path = std::str::from_utf8(entry.get(3..)?).ok()?;
        Some(path.to_owned())
    });
    Ok(private.split(paths.collect())?.work)
}
