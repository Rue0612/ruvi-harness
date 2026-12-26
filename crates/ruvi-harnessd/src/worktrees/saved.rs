//! Where a new agent starts: the user's files as they are saved, committed or
//! not (decision 0041).

use std::path::Path;

use super::accepted::SAVED_MESSAGE;
use super::changes::{exclude, nested_repositories};
use super::photo::global_ignore_file;
use super::tree_draft::{INDEX_ENV, TreeDraft};
use super::{Identity, WorktreeError, WorktreeStore};

/// Git's setting that names a file with more ignore rules.
const EXCLUDES_FILE: &str = "core.excludesFile";

impl WorktreeStore {
    /// The commit with the project's files as they are on disk, new ones
    /// included and without what git ignores: `HEAD` when it has them all,
    /// and otherwise a marked one on top, on no branch. The user's own index
    /// and files are only read. `index` is where it is put together.
    ///
    /// # Errors
    /// When git or the file system fails, or a file can't be read.
    pub fn saved_files(&self, index: &Path, identity: &Identity) -> Result<String, WorktreeError> {
        let head = self.head()?;
        let project = self.repo();
        let index_text = index.to_string_lossy().into_owned();
        let draft = TreeDraft::new(self, index.to_path_buf())?;
        let git = |args: &[&str]| project.run_with_env(args, &[(INDEX_ENV, &index_text)]);
        self.copy_index_to(index, &head, git)?;
        let mut add = Vec::new();
        // The user's rules for every project, which the daemon's git doesn't
        // read, unless this one names its own.
        if project.run(&["config", "--get", EXCLUDES_FILE]).is_err()
            && let Some(file) = global_ignore_file()?
        {
            add.extend([
                "-c".to_owned(),
                format!("{EXCLUDES_FILE}={}", file.display()),
            ]);
        }
        add.extend(["add", "--all", "--", "."].map(str::to_owned));
        add.extend(nested_repositories(&project)?.iter().map(|p| exclude(p)));
        git(&add.iter().map(String::as_str).collect::<Vec<_>>())?;
        let saved = draft.commit(&head, SAVED_MESSAGE, identity)?;
        Ok(if self.same_files(&head, &saved)? {
            head
        } else {
            saved
        })
    }
}

#[cfg(test)]
#[path = "saved_tests.rs"]
mod tests;
