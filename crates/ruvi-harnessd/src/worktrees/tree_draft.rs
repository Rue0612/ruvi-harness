//! A tree put together in an index of its own, away from every checkout.
//!
//! Git joins what only one side changed, by object id alone: it reads no
//! file, writes none and runs no merge program. What both sides changed is
//! the caller's to join (`docs/collective-design.md` §8).

use std::path::{Path, PathBuf};

use collective::private_fs::create_private_dir;

use super::leftovers::LOCK_SUFFIX;
use super::{Identity, WorktreeError, WorktreeStore};
use crate::git::{Git, GitError};
use crate::git_reader::ObjectId;

/// Git's global option that turns off pathspec magic and globs.
const LITERAL_PATHSPECS: &str = "--literal-pathspecs";
/// Git's variable that names the index file.
pub(super) const INDEX_ENV: &str = "GIT_INDEX_FILE";
/// Git's mode of a file that is not executable.
const REGULAR_FILE_MODE: &str = "100644";
/// Git's mode of an executable file.
const EXECUTABLE_FILE_MODE: &str = "100755";

/// One file as a tree has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    /// Git's mode, in octal.
    pub mode: String,
    /// Its contents.
    pub blob: ObjectId,
}

impl TreeEntry {
    /// Whether it is a file, not a link or a submodule.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        [REGULAR_FILE_MODE, EXECUTABLE_FILE_MODE].contains(&self.mode.as_str())
    }
}

/// A path that both sides changed, each in its own way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contested {
    /// Path from the root of the repository.
    pub path: String,
    /// The version both sides started from.
    pub base: Option<TreeEntry>,
    /// The version of the side the other joins.
    pub current: Option<TreeEntry>,
    /// The version of the side that joins.
    pub other: Option<TreeEntry>,
}

impl Contested {
    fn new(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            base: None,
            current: None,
            other: None,
        }
    }

    /// Base, current and other.
    #[must_use]
    pub const fn sides(&self) -> [&Option<TreeEntry>; 3] {
        [&self.base, &self.current, &self.other]
    }

    /// Whether every side that has it has a file, not a link or a submodule.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.sides().into_iter().flatten().all(TreeEntry::is_plain)
    }

    /// The mode of the joined file: the one a side changed it to.
    #[must_use]
    pub fn mode(&self) -> Option<&str> {
        let [base, current, other] = self.sides().map(|s| s.as_ref().map(|e| e.mode.as_str()));
        if other.is_some() && other != base {
            other
        } else {
            current.or(other)
        }
    }
}

/// A tree that is being put together.
#[derive(Debug)]
pub struct TreeDraft<'a> {
    store: &'a WorktreeStore,
    index: PathBuf,
}

impl Drop for TreeDraft<'_> {
    fn drop(&mut self) {
        let _ = remove_index(&self.index);
    }
}

impl<'a> TreeDraft<'a> {
    /// An empty draft, kept in the file `index`. No other draft may use that
    /// file at the same time.
    ///
    /// # Errors
    /// When the directory of `index` can't be made, or an old one removed.
    pub fn new(store: &'a WorktreeStore, index: PathBuf) -> Result<Self, WorktreeError> {
        if let Some(dir) = index.parent() {
            create_private_dir(dir)?;
        }
        remove_index(&index)?;
        Ok(Self { store, index })
    }

    fn git(&self, args: &[&str]) -> Result<String, GitError> {
        let index = self.index.to_string_lossy();
        // Some commands want a directory of files, and touch none.
        let git = Git::in_worktree(self.store.common_dir(), self.store.repo_root());
        git.run_with_env(args, &[(INDEX_ENV, &index)])
    }

    /// Starts from the files of `commit`.
    ///
    /// # Errors
    /// When git fails.
    pub fn read(&self, commit: &str) -> Result<(), WorktreeError> {
        self.git(&["read-tree", commit])?;
        Ok(())
    }

    /// Joins the commits `current` and `other`, which both come from `base`.
    /// The draft holds everything only one side changed; the answer is what
    /// both did. Each of those needs a [`Self::put`] or a [`Self::remove`]
    /// before [`Self::commit`].
    ///
    /// # Errors
    /// When git fails, or a contested path isn't UTF-8.
    pub fn join(
        &self,
        base: &str,
        current: &str,
        other: &str,
    ) -> Result<Vec<Contested>, WorktreeError> {
        self.git(&[
            "read-tree",
            "-i",
            "-m",
            "--aggressive",
            base,
            current,
            other,
        ])?;
        let mut files: Vec<Contested> = Vec::new();
        for line in self.git(&["ls-files", "--unmerged", "-z"])?.split('\0') {
            let Some((entry, stage, path)) = parse_entry(line) else {
                continue;
            };
            if files.last().is_none_or(|file| file.path != path) {
                files.push(Contested::new(path));
            }
            if let Some(file) = files.last_mut() {
                match stage {
                    "1" => file.base = Some(entry),
                    "2" => file.current = Some(entry),
                    _ => file.other = Some(entry),
                }
            }
        }
        Ok(files)
    }

    /// The file at `path`, if the draft has it.
    ///
    /// # Errors
    /// When git fails.
    pub fn entry(&self, path: &str) -> Result<Option<TreeEntry>, WorktreeError> {
        let args = [LITERAL_PATHSPECS, "ls-files", "--stage", "-z", "--", path];
        Ok(self
            .git(&args)?
            .split('\0')
            .filter_map(parse_entry)
            .find_map(|(entry, _, found)| (found == path).then_some(entry)))
    }

    /// Puts `text` at `path`, as a file that is not executable unless `mode`
    /// says so.
    ///
    /// # Errors
    /// When git fails, or refuses the path.
    pub fn put(&self, path: &str, mode: Option<&str>, text: &str) -> Result<(), WorktreeError> {
        let blob = self.store_text(text)?;
        self.set(path, mode.unwrap_or(REGULAR_FILE_MODE), &blob)
    }

    /// Puts `text` at `path` as [`Self::put`] does, in place of anything there:
    /// also a directory, or a file where the path has one.
    ///
    /// # Errors
    /// When git fails.
    pub fn replace(&self, path: &str, text: &str) -> Result<(), WorktreeError> {
        let entry = format!("{REGULAR_FILE_MODE},{},{path}", self.store_text(text)?);
        self.git(&["update-index", "--add", "--replace", "--cacheinfo", &entry])?;
        Ok(())
    }

    fn store_text(&self, text: &str) -> Result<String, GitError> {
        let store = ["hash-object", "-w", "--stdin"];
        self.store.repo().run_with_input(&store, text)
    }

    /// Leaves `path` out.
    ///
    /// # Errors
    /// When git fails.
    pub fn remove(&self, path: &str) -> Result<(), WorktreeError> {
        self.git(&["update-index", "--force-remove", "--", path])?;
        Ok(())
    }

    /// Settles `file` with the version of its current side.
    ///
    /// # Errors
    /// When git fails.
    pub fn keep_current(&self, file: &Contested) -> Result<(), WorktreeError> {
        match &file.current {
            Some(entry) => self.set(&file.path, &entry.mode, entry.blob.as_str()),
            None => self.remove(&file.path),
        }
    }

    fn set(&self, path: &str, mode: &str, blob: &str) -> Result<(), WorktreeError> {
        let entry = format!("{mode},{blob},{path}");
        self.git(&["update-index", "--add", "--cacheinfo", &entry])?;
        Ok(())
    }

    /// Commits the draft on top of `parent`, on no branch, and answers the
    /// commit's id.
    ///
    /// # Errors
    /// When git fails, or a contested file was not settled.
    pub fn commit(
        &self,
        parent: &str,
        message: &str,
        identity: &Identity,
    ) -> Result<String, WorktreeError> {
        let tree = self.git(&["write-tree"])?;
        let args = ["commit-tree", "-p", parent, "-m", message, &tree];
        let id = self.store.repo().run_with_env(&args, &identity.env())?;
        Ok(id)
    }
}

/// `(entry, stage, path)` of one `ls-files --stage` line. Git was asked for
/// UTF-8 text, so a name in another encoding shows a replacement character,
/// which matches no file and is refused when it is set.
fn parse_entry(line: &str) -> Option<(TreeEntry, &str, &str)> {
    let (entry, path) = line.split_once('\t')?;
    let mut fields = entry.split(' ');
    let mode = fields.next()?.to_owned();
    let blob = ObjectId::parse(fields.next()?).ok()?;
    Some((TreeEntry { mode, blob }, fields.next()?, path))
}

/// Removes the index file, and the lock of a git that was stopped.
fn remove_index(index: &Path) -> std::io::Result<()> {
    let mut lock = index.as_os_str().to_owned();
    lock.push(LOCK_SUFFIX);
    for file in [index, Path::new(&lock)] {
        match std::fs::remove_file(file) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tree_draft_tests.rs"]
mod tests;
