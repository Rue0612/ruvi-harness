//! Where a new agent starts: the user's files as they are saved, committed or
//! not (decision 0041).

use std::path::Path;

use super::accepted::SAVED_MESSAGE;
use super::changes::{exclude, nested_repositories};
use super::ignored::EXCLUDES_FILE;
use super::tree_draft::TreeDraft;
use crate::git::{Git, INDEX_ENV};

use super::{Identity, WorktreeError, WorktreeStore};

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
        let project = self.project();
        let own = Git::in_worktree(&self.common_dir, &self.repo_root);
        let index_text = index.to_string_lossy().into_owned();
        let draft = TreeDraft::new(self, index.to_path_buf())?;
        let git = |args: &[&str]| own.run_with_env(args, &[(INDEX_ENV, &index_text)]);
        self.copy_index_to(index, &head, git)?;
        let mut add = Vec::new();
        if let Some(file) = self.ignore_file()? {
            let Some(named) = file.to_str() else {
                return Err(WorktreeError::NoIgnoreRules(Some(file)));
            };
            add.extend(["-c".to_owned(), format!("{EXCLUDES_FILE}={named}")]);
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

/// A file of a saved version, for an agent to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedText {
    /// There is no such file.
    None,
    /// It is a link, or longer than asked for.
    NotShown,
    /// Its whole text.
    Text(String),
}

/// How git lists a link and a file.
const LINK_MODE: &str = "120000";
const BLOB: &str = "blob";
/// How git lists a folder.
const TREE: &str = "tree";

impl WorktreeStore {
    /// The file `name` at the top of `commit`, up to `most` bytes. A link is
    /// not followed.
    ///
    /// # Errors
    /// When git fails.
    pub(crate) fn text_at(
        &self,
        commit: &str,
        name: &str,
        most: u64,
    ) -> Result<SavedText, WorktreeError> {
        let list = ["ls-tree", "--long", "--full-tree", commit, "--", name];
        let entry = self.repo().run(&list)?;
        let mut fields = entry.split_whitespace();
        let (mode, kind) = (fields.next(), fields.next());
        let (Some(mode), Some(BLOB), Some(id)) = (mode, kind, fields.next()) else {
            return Ok(SavedText::None);
        };
        let size = fields.next().and_then(|size| size.parse::<u64>().ok());
        if mode == LINK_MODE || size.is_none_or(|size| size > most) {
            return Ok(SavedText::NotShown);
        }
        let text = self.repo().run_raw_bytes(&["cat-file", BLOB, id])?;
        Ok(SavedText::Text(String::from_utf8_lossy(&text).into_owned()))
    }

    /// Whether `commit` has `path`: a file, a link or a folder, and only a
    /// folder with a `/` at the end.
    ///
    /// # Errors
    /// When git fails.
    pub(crate) fn has_at(&self, commit: &str, path: &str) -> Result<bool, WorktreeError> {
        let name = path.strip_suffix('/').unwrap_or(path);
        let list = ["ls-tree", "-z", "--full-tree", commit, "--", name];
        let listed = self.repo().run(&list)?;
        // Git also takes patterns: only the path itself counts.
        let its = |entry: &str| {
            let (fields, found) = entry.split_once('\t')?;
            (found == name).then(|| name == path || fields.split(' ').nth(1) == Some(TREE))
        };
        Ok(listed.split('\0').find_map(its) == Some(true))
    }
}

#[cfg(test)]
#[path = "saved_tests.rs"]
mod tests;
