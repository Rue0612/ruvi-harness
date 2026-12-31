//! The files that never get into an agent's commits, whatever the ignore rules
//! in its worktree say (harness decision `0148`): those that
//! `.worktreeinclude` names and git ignores in the project.

use std::collections::HashSet;
use std::io;
use std::path::Path;

use super::include::{IncludeRule, names, read_rules};
use super::tree_now::split_nul;
use super::{WorktreeError, WorktreeStore};
use crate::git::Git;

/// Tells the private files of a project. Both kinds of rules are read in the
/// project, which an agent can't write.
pub(super) struct Private {
    project: Git,
    rules: Vec<IncludeRule>,
}

/// New files of a worktree.
pub(super) struct Split {
    /// What the agent made.
    pub(super) work: Vec<String>,
    /// What stays out of every commit.
    pub(super) private: Vec<String>,
}

impl WorktreeStore {
    /// Tells the private files of this project.
    pub(super) fn private(&self) -> Result<Private, WorktreeError> {
        Ok(Private {
            project: self.project(),
            rules: read_rules(&self.repo_root)?.unwrap_or_default(),
        })
    }
}

impl Private {
    /// Whether the project has no such files.
    pub(super) const fn is_none(&self) -> bool {
        self.rules.is_empty()
    }

    /// Tells the private ones of `paths` apart.
    pub(super) fn split(&self, paths: Vec<String>) -> Result<Split, WorktreeError> {
        let named = paths
            .iter()
            .filter(|path| names(&self.rules, Path::new(path)));
        let named: Vec<_> = named.cloned().collect();
        let ignored: HashSet<_> = if named.is_empty() {
            HashSet::new()
        } else {
            self.project.ignored_of(&named)?.into_iter().collect()
        };
        let (private, work) = paths.into_iter().partition(|path| ignored.contains(path));
        Ok(Split { work, private })
    }

    /// Fails when the index of `git` has a private file that its `HEAD` has
    /// not: the agent may be running, and can change its ignore rules while
    /// git reads them.
    pub(super) fn check_added(&self, git: &Git) -> Result<(), WorktreeError> {
        if self.is_none() {
            return Ok(());
        }
        let args = ["diff-index", "--cached", "--diff-filter=A", "--name-only"];
        let args = [&args[..], &["--no-renames", "-z", "HEAD", "--"]].concat();
        let added = split_nul(&git.run_raw_bytes(&args)?);
        match self.split(added)?.private.first() {
            None => Ok(()),
            Some(path) => Err(io::Error::other(format!(
                "`{path}` is private, but got into the agent's work"
            ))
            .into()),
        }
    }
}

#[cfg(test)]
#[path = "private_tests.rs"]
mod tests;
