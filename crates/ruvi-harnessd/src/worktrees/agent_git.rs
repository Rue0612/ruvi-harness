//! The git directory a sandboxed worktree sees (decision 0018).
//!
//! The repository's own git directory never enters a sandbox. Each worktree
//! gets a small one of its own, written only by the daemon: the version the
//! work started from, cut from what came before, the checkpoints made since,
//! one branch and one index. The daemon itself keeps using the repository's
//! records, so reviews, checkpoints and merges don't depend on this copy.
//!
//! The text of env files stays out of it ([`HiddenFiles`]).

use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::ZoneGit;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use super::agent_git_hidden::HiddenFiles;
use super::leftovers::{LOCK_SUFFIX, before_first_use};
use super::{DOT_GIT, WorktreeError, WorktreeStore};
use crate::git::{Git, GitError};
use crate::git_reader::ALTERNATES_FILE;
use crate::worktrees::closed::delete;

/// The file mounted over the worktree's `.git`. Directories without it are
/// made again: `link` marks the ones from before env files were hidden.
const LINK_FILE: &str = "gitlink";
/// Git's file naming the commits whose parents are absent.
pub(super) const SHALLOW_FILE: &str = "shallow";
/// Git's index, inside a git directory.
pub(super) const INDEX_FILE: &str = "index";
/// Git's configuration, inside a git directory.
pub(super) const CONFIG_FILE: &str = "config";
/// File that sends git to another directory for all that worktrees share.
const COMMON_DIR_FILE: &str = "commondir";
/// Objects, inside a git directory.
pub(super) const OBJECTS_DIR: &str = "objects";
/// Git's variable that names the objects directory it writes in.
const OBJECTS_ENV: &str = "GIT_OBJECT_DIRECTORY";
/// Git's variable that names the ones it reads too.
const LENDERS_ENV: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";
/// Start of the name of a pack that git is still writing.
pub(super) const HALF_PACK_PREFIX: &str = "tmp_";
/// Packs, inside a git directory.
pub(super) const PACK_DIR: &str = "objects/pack";
/// Start of a pack's file names.
pub(super) const PACK_PREFIX: &str = "pack";
/// `core` settings that decide how files are compared with the index. Without
/// the repository's own, unchanged files would show as changed.
const FILE_SETTINGS: &[&str] = &[
    "autocrlf",
    "eol",
    "filemode",
    "ignorecase",
    "precomposeunicode",
    "symlinks",
];
/// The only values of [`FILE_SETTINGS`] that are copied.
const FILE_SETTING_VALUES: &[&str] = &["true", "false", "input", "lf", "crlf", "native"];

/// Start of the `core` section added to the configuration: a reflog would
/// name commits that a new start removed.
const NO_REFLOG: &str = "[core]\n\tlogallrefupdates = false\n";

/// Where one worktree's own git directory lives, outside the worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentGit {
    root: PathBuf,
    dir: PathBuf,
    link: PathBuf,
}

impl AgentGit {
    /// The git directory kept under `root`, which holds nothing else.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            dir: root.join(DOT_GIT),
            link: root.join(LINK_FILE),
            root,
        }
    }

    /// The paths a sandbox mounts.
    #[must_use]
    pub fn zone(&self) -> ZoneGit<'_> {
        ZoneGit {
            dir: &self.dir,
            link: &self.link,
        }
    }

    /// Deletes it.
    pub(super) fn remove(&self) -> std::io::Result<()> {
        match delete(&self.root) {
            Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }

    /// The text of the file mounted over the worktree's `.git`.
    fn link_text(&self) -> String {
        format!("gitdir: {}\n", self.dir.display())
    }

    /// Whether it was made to the end, and nothing in it leads elsewhere. Only the daemon writes there,
    /// but it would follow what somebody else put.
    fn is_whole(&self) -> std::io::Result<bool> {
        let is_dir = |path: &Path| fs::symlink_metadata(path).is_ok_and(|found| found.is_dir());
        let is_file = |path: &Path| fs::symlink_metadata(path).is_ok_and(|found| found.is_file());
        let made = is_dir(&self.root)
            && is_dir(&self.dir)
            && is_file(&self.link)
            && fs::read(&self.link)? == self.link_text().into_bytes();
        let leads_away = [&format!("{OBJECTS_DIR}/{ALTERNATES_FILE}"), COMMON_DIR_FILE]
            .into_iter()
            .any(|file| fs::symlink_metadata(self.dir.join(file)).is_ok());
        Ok(made
            && !leads_away
            && !holds(&self.dir, &|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_symlink())
            })?)
    }

    /// Whether it has a lock of git's.
    fn has_lock(&self) -> std::io::Result<bool> {
        holds(&self.dir, &|entry| {
            entry.file_name().to_string_lossy().ends_with(LOCK_SUFFIX)
        })
    }

    /// Git run on this directory alone, away from the worktree's files. The
    /// directory is named, so git never looks for another one around it.
    fn git(&self) -> Git {
        Git::in_worktree(&self.dir, &self.root)
    }

    /// The commit it is at, once it was filled.
    fn head(&self) -> Option<String> {
        self.git().run(&["rev-parse", "--verify", "HEAD"]).ok()
    }
}

impl WorktreeStore {
    /// Brings `git` to the commit checked out at `worktree`, creating it the
    /// first time; does nothing when it is already there.
    ///
    /// A commit made right on top of the last one is added to it. After
    /// anything else, such as a merge or a rebase, it starts over from the
    /// new commit, so no history the worktree did not make gets in.
    ///
    /// # Errors
    /// When the worktree is gone, or git or the file system fails.
    pub fn sync_agent_git(
        &self,
        worktree: &Path,
        branch: &str,
        git: &AgentGit,
    ) -> Result<(), WorktreeError> {
        let real_dir = self
            .record_of(worktree)
            .ok_or_else(|| WorktreeError::Gone(worktree.to_string_lossy().into_owned()))?;
        let real = self.git_of(&real_dir, worktree)?;
        let tip = real.run(&["rev-parse", "--verify", "HEAD^{commit}"])?;
        let tip = tip.as_str();
        let mut whole = git.is_whole()?;
        before_first_use(&git.dir, || {
            whole = whole && !git.has_lock()?;
            Ok(true)
        })?;
        if !whole {
            self.create_agent_git(&real, branch, git)?;
        }
        let old = git.head();
        if old.as_deref() == Some(tip) {
            return Ok(());
        }
        let parents = real.run(&["rev-parse", &format!("{tip}^@")])?;
        let hidden = HiddenFiles::of(&real, tip)?;
        let without = hidden.exclusions();
        let packs = git.dir.join(PACK_DIR);
        remove_half_packs(&packs)?;
        let pack = |revisions: &str| self.pack_into(&real, git, revisions);
        // `--shallow` hides a commit's parents from the walk: it keeps older
        // objects out of a new start, and does not take them for granted when
        // the new commit brings one of them back.
        if let Some(old) = old.filter(|old| *old == parents) {
            pack(&format!("--shallow {old}\n{tip}\n^{old}\n{without}"))?;
            hidden.replace_texts(&git.git())?;
            copy_index(&real_dir, git, tip)?;
            hidden.skip_in_index(&git.git())?;
            set_head(git, branch, tip)?;
        } else {
            let kept = pack(&format!("--shallow {tip}\n{tip}\n{without}"))?;
            fs::write(git.dir.join(SHALLOW_FILE), format!("{tip}\n"))?;
            hidden.replace_texts(&git.git())?;
            copy_index(&real_dir, git, tip)?;
            hidden.skip_in_index(&git.git())?;
            set_head(git, branch, tip)?;
            remove_other_packs(&packs, &kept)?;
        }
        Ok(())
    }

    /// Packs `revisions` of `real` into `git`, and answers the pack's id. Git
    /// writes only there, also while the pack is half done: it takes `git` for
    /// its objects directory, and only reads the repository's.
    fn pack_into(&self, real: &Git, git: &AgentGit, revisions: &str) -> Result<String, GitError> {
        let base = git.dir.join(PACK_DIR).join(PACK_PREFIX);
        let args = ["pack-objects", "--revs", "--quiet", &base.to_string_lossy()];
        let own = git.dir.join(OBJECTS_DIR);
        let lender = quoted(&self.common_dir.join(OBJECTS_DIR));
        let env = [
            (OBJECTS_ENV, &*own.to_string_lossy()),
            (LENDERS_ENV, &lender),
        ];
        real.run_with_env_and_input(&args, &env, revisions)
    }

    /// Creates `git` without any commit: no remotes, hooks or templates, and
    /// from the repository's configuration only [`FILE_SETTINGS`].
    fn create_agent_git(
        &self,
        real: &Git,
        branch: &str,
        git: &AgentGit,
    ) -> Result<(), WorktreeError> {
        // What a creation that stopped halfway left was never used.
        git.remove()?;
        ensure_private_dir(&git.root)?;
        let format = real.run(&["rev-parse", "--show-object-format"])?;
        let format = format!("--object-format={format}");
        let root = git.root.to_string_lossy();
        self.repo()
            .run(&["init", "--quiet", "--template=", &format, "--", &root])?;
        let mut config = fs::read_to_string(git.dir.join(CONFIG_FILE))?;
        config.push_str(&settings_of(real)?);
        fs::write(git.dir.join(CONFIG_FILE), config)?;
        git.git()
            .run(&["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")])?;
        // Last: it marks the directory as created.
        fs::write(&git.link, git.link_text())?;
        Ok(())
    }
}

/// The [`FILE_SETTINGS`] of the repository `git` runs in, as a configuration
/// section.
pub(super) fn settings_of(git: &Git) -> Result<String, GitError> {
    let list = ["config", "--list", "--no-includes", "-z"];
    Ok(file_settings(&git.run_raw_bytes(&list)?))
}

/// The [`FILE_SETTINGS`] in the output of `git config --list -z`, as a
/// configuration section.
pub(super) fn file_settings(listing: &[u8]) -> String {
    let text = String::from_utf8_lossy(listing);
    let mut section = String::from(NO_REFLOG);
    for (name, value) in text.split('\0').filter_map(|line| line.split_once('\n')) {
        let value = value.to_ascii_lowercase();
        if let Some(key) = name.strip_prefix("core.")
            && FILE_SETTINGS.contains(&key)
            && FILE_SETTING_VALUES.contains(&value.as_str())
        {
            let _ = writeln!(section, "\t{key} = {value}");
        }
    }
    section
}

/// Points the branch of `git` at `tip`. Runs after the objects and the index
/// are there: a branch at `tip` means nothing is missing.
fn set_head(git: &AgentGit, branch: &str, tip: &str) -> Result<(), GitError> {
    git.git()
        .run(&["update-ref", &format!("refs/heads/{branch}"), tip])?;
    Ok(())
}

/// Gives `git` an index of `tip`. It starts from the worktree's own index,
/// which knows the size and time of every file: a sandbox can't save them,
/// so without them each `git status` would read every file again.
fn copy_index(real_dir: &Path, git: &AgentGit, tip: &str) -> Result<(), WorktreeError> {
    let (source, index) = (real_dir.join(INDEX_FILE), git.dir.join(INDEX_FILE));
    // What is staged but not committed is not in `git`, hence `--reset`.
    let reset = || git.git().run(&["read-tree", "--reset", tip]);
    if fs::symlink_metadata(&source).is_ok_and(|meta| meta.is_file()) {
        fs::copy(&source, &index)?;
        if reset().is_ok() {
            return Ok(());
        }
    }
    // An index that is no use alone, such as a split one: start without it.
    if index.exists() {
        fs::remove_file(&index)?;
    }
    reset()?;
    Ok(())
}

/// `path` as git reads it in a list: without the quotes, a `:` would end it.
fn quoted(path: &Path) -> String {
    let path = path.to_string_lossy();
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Whether something in the directory `dir`, at any depth, is as `wanted`.
fn holds(dir: &Path, wanted: &impl Fn(&fs::DirEntry) -> bool) -> std::io::Result<bool> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if wanted(&entry) || (entry.file_type()?.is_dir() && holds(&entry.path(), wanted)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Deletes the packs git did not finish: a kill or a full disk leaves them.
fn remove_half_packs(packs: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(packs)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(HALF_PACK_PREFIX)
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Deletes every pack that is not one of `kept`, the ids git printed.
fn remove_other_packs(packs: &Path, kept: &str) -> std::io::Result<()> {
    for entry in fs::read_dir(packs)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !kept.lines().any(|id| name.contains(id)) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "agent_git_tests.rs"]
mod tests;
