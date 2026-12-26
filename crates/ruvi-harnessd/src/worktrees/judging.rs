//! A judging test on top of an agent's work (decision `0047`).

use std::path::PathBuf;

use super::tree_draft::TreeDraft;
use super::{Identity, WorktreeError, WorktreeStore};

/// Message of the commits that hold one. They are on no branch.
const MESSAGE: &str = "Add the test that judged this work";

impl WorktreeStore {
    /// `commit` with a test, its path and its whole text, on top. What the
    /// agent left at that path goes. The tree is put together in `index`.
    ///
    /// # Errors
    /// When git fails.
    pub fn with_test(
        &self,
        index: PathBuf,
        commit: &str,
        (path, text): (&str, &str),
        identity: &Identity,
    ) -> Result<String, WorktreeError> {
        let draft = TreeDraft::new(self, index)?;
        draft.read(commit)?;
        draft.replace(path, text)?;
        draft.commit(commit, MESSAGE, identity)
    }

    /// Whether the file at `path` of `commit` has exactly `text`.
    #[must_use]
    pub fn has_text(&self, commit: &str, path: &str, text: &str) -> bool {
        let file = format!("{commit}:{path}");
        let found = ["rev-parse", "--verify", "--end-of-options", &file];
        let wanted = ["hash-object", "--stdin"];
        match (
            self.repo().run(&found),
            self.repo().run_with_input(&wanted, text),
        ) {
            (Ok(found), Ok(wanted)) => found == wanted,
            _ => false,
        }
    }
}

#[cfg(test)]
#[path = "judging_tests.rs"]
mod tests;
