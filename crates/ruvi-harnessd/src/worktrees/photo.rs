//! A throwaway copy of the user's project as it is now, to test work on
//! ([decision 0029](../../../../docs/decisions/0029-proofs-on-your-files.md)).
//!
//! It lives in a repository of its own under the daemon's data directory,
//! which reads the project's objects and never writes to the project's Git.
//! What the user has not committed is only there, so erasing its objects
//! erases the copy.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use collective::private_fs::create_private_dir;

use super::agent_git::{CONFIG_FILE, INDEX_FILE, settings_of};
use super::changes::{exclude, nested_repositories};
use super::leftovers::LOCK_SUFFIX;
use super::scratch::scratch_git;
use super::tree_draft::TreeDraft;
use super::{DOT_GIT, Identity, WorktreeError, WorktreeStore};
use crate::git::{Git, GitError};
use crate::git_reader::{ALTERNATES_FILE, alternates_line};

/// The repository's directory, next to its worktrees.
const REPO_DIR: &str = "copy";
/// The index of a [`TreeDraft`], next to it.
const DRAFT_INDEX: &str = "draft-index";
/// Objects, inside a git directory.
const OBJECTS_DIR: &str = "objects";
/// Directory of an objects directory that holds no object.
const OBJECTS_INFO: &str = "info";
/// The ignore rules of one repository alone, inside a git directory.
const EXCLUDE_FILE: &str = "info/exclude";
/// The user's own ignore rules when their Git config names no other file,
/// under `$XDG_CONFIG_HOME` or `~/.config`.
const DEFAULT_IGNORE_FILE: &str = "git/ignore";
/// Message of every commit here. No one sees them.
const MESSAGE: &str = "copy";

/// A file whose open text counts instead of the one on disk.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct OpenText {
    /// Path from the root of the repository.
    pub path: String,
    /// The text in the editor.
    pub text: String,
}

/// The copy. Dropping it erases everything of the user's from it.
#[derive(Debug)]
pub struct Photo<'a> {
    project: &'a WorktreeStore,
    store: WorktreeStore,
    /// Holds the repository and its worktrees.
    dir: PathBuf,
    worktrees: &'a [&'a str],
    /// What the worktrees go back to.
    rest: &'a str,
}

impl Drop for Photo<'_> {
    fn drop(&mut self) {
        if self.erase().is_err() {
            // What can't be cleaned goes away whole. If that fails too, the
            // next run finds it and tries again.
            let _ = wipe(&self.dir, self.worktrees);
        }
    }
}

impl<'a> Photo<'a> {
    /// The copy of `project` kept in `dir`, still empty. `worktrees` are the
    /// names in `dir` of the checkouts made of it, which go back to the
    /// commit `rest` of the project in the end. One at a time for each `dir`.
    ///
    /// # Errors
    /// When git or the file system fails.
    pub fn new(
        project: &'a WorktreeStore,
        dir: &Path,
        worktrees: &'a [&'a str],
        rest: &'a str,
    ) -> Result<Self, WorktreeError> {
        for name in worktrees {
            // Older versions made them worktrees of the project itself.
            if project.record_of(&dir.join(name)).is_some() {
                project.remove_scratch(&dir.join(name))?;
            }
        }
        let root = dir.join(REPO_DIR);
        if !is_clean(&root) {
            wipe(dir, worktrees)?;
        }
        if !root.exists() {
            create(project, &root)?;
        }
        Ok(Self {
            project,
            // Its own agents would go under `dir`, but it never has any.
            store: WorktreeStore::open(&root, dir)?,
            dir: dir.to_path_buf(),
            worktrees,
            rest,
        })
    }

    /// The copy's repository, for its worktrees and objects.
    #[must_use]
    pub const fn store(&self) -> &WorktreeStore {
        &self.store
    }

    /// Where the copy and its worktrees are.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The objects directory the copy borrows from.
    #[must_use]
    pub fn lender(&self) -> PathBuf {
        self.project.common_dir.join(OBJECTS_DIR)
    }

    /// A tree to put together in the copy.
    ///
    /// # Errors
    /// When the file system fails.
    pub fn draft(&self) -> Result<TreeDraft<'_>, WorktreeError> {
        TreeDraft::new(&self.store, self.dir.join(DRAFT_INDEX))
    }

    /// Commits the project's files as they are on disk, new ones included,
    /// with `open` in place of theirs. Leaves out what git ignores, also by
    /// `ignored`, the user's own rules. Answers the commit's id.
    ///
    /// # Errors
    /// When git or the file system fails, or a file can't be read.
    pub fn take(
        &self,
        open: &[OpenText],
        ignored: &str,
        identity: &Identity,
    ) -> Result<String, WorktreeError> {
        let head = self.project.head()?;
        let git_dir = self.store.common_dir();
        // The last rule that matches wins, and the project's come last.
        let own = read_or_empty(&self.project.common_dir.join(EXCLUDE_FILE))?;
        create_private_dir(&git_dir.join(OBJECTS_INFO))?;
        fs::write(git_dir.join(EXCLUDE_FILE), format!("{ignored}\n{own}"))?;
        let git = Git::in_worktree(git_dir, &self.project.repo_root);
        self.seed_index(&git, &head)?;
        let mut add = vec!["add".to_owned(), "--all".into(), "--".into(), ".".into()];
        add.extend(nested_repositories(&git)?.iter().map(|path| exclude(path)));
        git.run(&add.iter().map(String::as_str).collect::<Vec<_>>())?;
        let draft = self.draft()?;
        draft.read(&git.run(&["write-tree"])?)?;
        for file in open {
            let mode = draft.entry(&file.path)?.map(|entry| entry.mode);
            draft.put(&file.path, mode.as_deref(), &file.text)?;
        }
        draft.commit(&head, MESSAGE, identity)
    }

    /// Starts from the project's own index, which knows the size and time of
    /// every file, so that only changed ones are read.
    fn seed_index(&self, git: &Git, head: &str) -> Result<(), WorktreeError> {
        let index = self.store.common_dir().join(INDEX_FILE);
        self.project
            .copy_index_to(&index, head, |args| git.run(args))
    }

    /// Commits `draft` on top of `parent`.
    ///
    /// # Errors
    /// When git fails.
    pub fn commit(
        draft: &TreeDraft<'_>,
        parent: &str,
        identity: &Identity,
    ) -> Result<String, WorktreeError> {
        draft.commit(parent, MESSAGE, identity)
    }

    /// Takes the worktrees back to `rest` and deletes every object that is
    /// only here.
    fn erase(&self) -> Result<(), WorktreeError> {
        for name in self.worktrees {
            let worktree = self.dir.join(name);
            if worktree.exists() {
                self.store.prepare_scratch(&worktree, self.rest, None)?;
            }
        }
        let git_dir = self.store.common_dir();
        for file in [INDEX_FILE, EXCLUDE_FILE] {
            remove_file(&git_dir.join(file))?;
        }
        for entry in own_objects(&git_dir.join(OBJECTS_DIR))? {
            fs::remove_dir_all(entry)?;
        }
        Ok(())
    }
}

/// Makes the repository at `root`, which borrows the objects of `project`
/// and takes from its configuration only how files compare.
fn create(project: &WorktreeStore, root: &Path) -> Result<(), WorktreeError> {
    create_private_dir(root)?;
    let real = project.repo();
    let format = real.run(&["rev-parse", "--show-object-format"])?;
    let format = format!("--object-format={format}");
    let path = root.to_string_lossy();
    real.run(&["init", "--quiet", "--template=", &format, "--", &path])?;
    let git_dir = root.join(DOT_GIT);
    let mut config = fs::read_to_string(git_dir.join(CONFIG_FILE))?;
    config.push_str(&settings_of(&real)?);
    fs::write(git_dir.join(CONFIG_FILE), config)?;
    let lender = fs::canonicalize(project.common_dir.join(OBJECTS_DIR))?;
    let line = alternates_line(&lender).map_err(std::io::Error::other)?;
    fs::write(git_dir.join(OBJECTS_DIR).join(ALTERNATES_FILE), line)?;
    Ok(())
}

/// Whether the repository at `root` is missing, or whole and without objects
/// of its own: a run that was stopped leaves some, or git's lock.
fn is_clean(root: &Path) -> bool {
    let objects = root.join(DOT_GIT).join(OBJECTS_DIR);
    let index_lock = format!("{INDEX_FILE}{LOCK_SUFFIX}");
    !root.exists()
        || (objects.join(ALTERNATES_FILE).is_file()
            && !root.join(DOT_GIT).join(index_lock).exists()
            && own_objects(&objects).is_ok_and(|own| own.is_empty()))
}

/// The directories of `objects` that hold objects.
fn own_objects(objects: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut own = Vec::new();
    for entry in fs::read_dir(objects)? {
        let path = entry?.path();
        if path.file_name().is_some_and(|name| name != OBJECTS_INFO)
            && fs::read_dir(&path)?.next().is_some()
        {
            own.push(path);
        }
    }
    Ok(own)
}

/// Deletes the repository and its worktrees. Compiled files stay.
fn wipe(dir: &Path, worktrees: &[&str]) -> std::io::Result<()> {
    remove_file(&dir.join(DRAFT_INDEX))?;
    for name in worktrees {
        scratch_git(&dir.join(name)).remove()?;
    }
    for name in worktrees.iter().chain([&REPO_DIR]) {
        match fs::remove_dir_all(dir.join(name)) {
            Err(err) if err.kind() != ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    Ok(())
}

fn remove_file(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// The text at `path`, or none when there is no such file.
fn read_or_empty(path: &Path) -> std::io::Result<String> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(err),
    }
}

impl WorktreeStore {
    /// Copies the project's index to the file `index`, which `git` uses, or
    /// starts it from the files of `head`.
    pub(super) fn copy_index_to(
        &self,
        index: &Path,
        head: &str,
        git: impl Fn(&[&str]) -> Result<String, GitError>,
    ) -> Result<(), WorktreeError> {
        if copy_with_time(&self.common_dir.join(INDEX_FILE), index).is_ok()
            && git(&["ls-files", "--error-unmatch", "--", "."]).is_ok()
        {
            return Ok(());
        }
        // One that is no use alone, such as a split one: start without it.
        remove_file(index)?;
        git(&["read-tree", head])?;
        Ok(())
    }
}

/// Copies an index with its time. Git reads a file again when it is as new as
/// the index: a newer copy would hide what was saved right after it.
fn copy_with_time(from: &Path, to: &Path) -> std::io::Result<()> {
    // First, so that an index replaced meanwhile only looks older.
    let time = fs::metadata(from)?.modified()?;
    fs::copy(from, to)?;
    fs::File::options()
        .append(true)
        .open(to)?
        .set_modified(time)
}

/// The ignore rules the user keeps for every project. The daemon's git reads
/// no global config, so without them a file the user never commits would get
/// into the copy.
///
/// # Errors
/// When the file is there and can't be read.
pub fn global_ignore_rules() -> Result<String, WorktreeError> {
    let file = global_ignore_file()?;
    Ok(file.map_or(Ok(String::new()), |file| read_or_empty(&file))?)
}

/// The file with those rules, which may not exist.
pub(super) fn global_ignore_file() -> Result<Option<PathBuf>, WorktreeError> {
    let named = Command::new("git")
        .args(["config", "--global", "--includes", "--type=path"])
        .args(["--get", "core.excludesFile"])
        .output()?;
    let named = String::from_utf8_lossy(&named.stdout).trim().to_owned();
    if !named.is_empty() {
        return Ok(Some(PathBuf::from(named)));
    }
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let config = var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| Path::new(&home).join(".config")));
    Ok(config.map(|config| config.join(DEFAULT_IGNORE_FILE)))
}

#[cfg(test)]
#[path = "photo_tests.rs"]
mod tests;
