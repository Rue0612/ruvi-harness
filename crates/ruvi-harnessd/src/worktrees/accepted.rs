//! Where the code accepted in reviews is kept until the user commits it
//! (storage not decided yet).

use super::{WorktreeError, WorktreeStore};

/// The reference to the accepted line: one commit on top of the `HEAD` it
/// was made for. It is no branch, so `git branch`, `git log` and a plain
/// `git push` don't see it.
pub const ACCEPTED_REF: &str = "refs/ruvi/accepted";
/// Git's global setting that keeps no list of a reference's old values: an
/// older accepted line is never needed again.
const NO_REFLOG: &str = "core.logAllRefUpdates=false";

/// The kept commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    /// Its id.
    pub commit: String,
    /// The `HEAD` it was made on top of.
    pub fork: String,
}

impl WorktreeStore {
    /// The commit the main worktree is at.
    ///
    /// # Errors
    /// When git fails.
    pub fn head(&self) -> Result<String, WorktreeError> {
        Ok(self
            .repo()
            .run(&["rev-parse", "--verify", "HEAD^{commit}"])?)
    }

    /// The kept commit, if any.
    ///
    /// # Errors
    /// When git fails.
    pub fn accepted(&self) -> Result<Option<Accepted>, WorktreeError> {
        let format = "--format=%(objectname) %(parent)";
        let found = self.repo().run(&["for-each-ref", format, ACCEPTED_REF])?;
        Ok(found.split_once(' ').map(|(commit, fork)| Accepted {
            commit: commit.to_owned(),
            fork: fork.to_owned(),
        }))
    }

    /// Keeps `commit`, in place of the one kept before. Keeps none when it
    /// holds the same files as its parent.
    ///
    /// # Errors
    /// When git fails.
    pub fn keep_accepted(&self, commit: &str) -> Result<(), WorktreeError> {
        let tree = |of: &str| self.repo().run(&["rev-parse", &format!("{of}^{{tree}}")]);
        if tree(commit)? == tree(&format!("{commit}^"))? {
            self.repo().run(&["update-ref", "-d", ACCEPTED_REF])?;
        } else {
            let args = ["-c", NO_REFLOG, "update-ref", ACCEPTED_REF, commit];
            self.repo().run(&args)?;
        }
        Ok(())
    }

    /// Whether `older` is `newer` or one of the commits behind it.
    #[must_use]
    pub fn is_ancestor(&self, older: &str, newer: &str) -> bool {
        let ask = ["merge-base", "--is-ancestor", older, newer];
        self.repo().run(&ask).is_ok()
    }
}

#[cfg(test)]
#[path = "accepted_tests.rs"]
mod tests;
