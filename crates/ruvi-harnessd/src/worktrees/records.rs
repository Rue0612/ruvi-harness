//! Making worktrees, and Git's records of them.
//!
//! The daemon may see only part of the user's files, so a worktree it can't
//! find is not a worktree that is gone. `git worktree prune` would remove the
//! record of each of those: no record is touched here but the one of the path
//! that is asked for.
//!
//! Git can be stopped at any moment. While it makes a worktree, that one has a
//! lock with the reason [`MAKING`]. Left there, it says that files are missing:
//! nobody worked in it yet, and it is made again.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock, RwLockWriteGuard};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use super::closed::delete;
use super::{
    AgentWorktree, BRANCH_PREFIX, DOT_GIT, GIT_WORKTREES_DIR, GITDIR_FILE, WorktreeError,
    WorktreeStore, leftovers,
};

/// Read while a worktree is made, written to remove one or its record.
static RECORDS: RwLock<()> = RwLock::new(());

/// The reason of Git's lock on a worktree that is being made.
pub(super) const MAKING: &str = "ruvi-harness: being made";
/// The file of a record that locks its worktree, and holds the reason.
const LOCKED_FILE: &str = "locked";
/// The file of a record that says where the project's git directory is.
const COMMON_DIR_FILE: &str = "commondir";
/// What git writes there.
const COMMON_DIR_TEXT: &str = "../..\n";
/// Start of the name a worktree gets for as long as its files are deleted.
/// No agent has such an id.
pub(super) const REMOVING_PREFIX: &str = ".removing-";
/// How many removals of one worktree may be left undeleted.
const MOST_REMOVALS_LEFT: u32 = 1000;

/// What a new worktree has checked out.
#[derive(Clone, Copy, Debug)]
pub(super) enum Checkout<'a> {
    /// A new branch, at a commit.
    NewBranch(&'a str, &'a str),
    /// A branch that is there.
    Branch(&'a str),
    /// A commit, on no branch.
    Detached(&'a str),
}

/// `path` with links resolved, also when the end of it is gone.
pub(super) fn canonical(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if parent != Path::new("") => canonical(parent).join(name),
            _ => path.to_path_buf(),
        })
}

fn record_in(records: &Path, path: &Path) -> Option<PathBuf> {
    let wanted = canonical(&path.join(DOT_GIT));
    let entries = fs::read_dir(records).ok()?;
    entries.flatten().map(|e| e.path()).find(|entry| {
        fs::read_to_string(entry.join(GITDIR_FILE))
            // It can be relative to the record.
            .is_ok_and(|text| canonical(&entry.join(text.trim_end())) == wanted)
    })
}

fn alone() -> RwLockWriteGuard<'static, ()> {
    RECORDS.write().unwrap_or_else(PoisonError::into_inner)
}

/// The reason `record` is locked for, if it is.
fn lock_reason(record: &Path) -> io::Result<Option<String>> {
    match fs::read(record.join(LOCKED_FILE)) {
        Ok(reason) => Ok(Some(String::from_utf8_lossy(&reason).trim().to_owned())),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Where git says the linked worktrees of the repository `common_dir` are.
pub(super) fn worktrees_of(common_dir: &Path) -> Vec<PathBuf> {
    let records = fs::read_dir(common_dir.join(GIT_WORKTREES_DIR));
    let records = records.into_iter().flatten().flatten().map(|e| e.path());
    records
        .filter_map(|record| {
            let text = fs::read_to_string(record.join(GITDIR_FILE)).ok()?;
            let link = canonical(&record.join(text.trim_end()));
            link.parent().map(Path::to_path_buf)
        })
        .collect()
}

/// Whether there is no worktree at `path`. Fails when that can't be known.
fn is_gone(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path.join(DOT_GIT)) {
        Ok(_) => Ok(false),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(true),
        Err(err) => Err(err),
    }
}

impl WorktreeStore {
    /// The git directory whose `gitdir` file names the `.git` of the worktree
    /// at `path`.
    pub(crate) fn record_of(&self, path: &Path) -> Option<PathBuf> {
        record_in(&self.records_dir(), path)
    }

    /// [`Self::record_of`] a worktree of an agent, or one the user made.
    pub(crate) fn user_record_of(&self, path: &Path) -> Option<PathBuf> {
        let theirs = || record_in(&self.project_dir.join(GIT_WORKTREES_DIR), path);
        self.record_of(path).or_else(theirs)
    }

    /// [`Self::record_of`] a worktree that is there and was made to the end.
    pub(super) fn whole_record_of(&self, path: &Path) -> Option<PathBuf> {
        self.record_of(path).filter(|record| {
            is_gone(path).is_ok_and(|gone| !gone)
                && lock_reason(record).is_ok_and(|reason| reason.as_deref() != Some(MAKING))
        })
    }

    /// Writes what a git that was killed at that moment did not, in the record
    /// of a worktree it was making. While that file is empty, most git commands
    /// fail in all of the project. A git that still runs writes the same.
    pub(super) fn mend_records(&self) -> io::Result<()> {
        leftovers::before_first_use(&self.records_dir(), || {
            let records = match fs::read_dir(self.records_dir()) {
                // Making a worktree says so.
                Err(err)
                    if [ErrorKind::NotFound, ErrorKind::NotADirectory].contains(&err.kind()) =>
                {
                    return Ok(true);
                }
                records => records?,
            };
            for record in records {
                let record = record?.path();
                let file = record.join(COMMON_DIR_FILE);
                if fs::symlink_metadata(&file)
                    .is_ok_and(|found| found.is_file() && found.len() == 0)
                    && lock_reason(&record)?.as_deref() == Some(MAKING)
                {
                    fs::write(file, COMMON_DIR_TEXT)?;
                }
            }
            Ok(true)
        })
    }

    fn records_dir(&self) -> PathBuf {
        self.common_dir.join(GIT_WORKTREES_DIR)
    }

    /// Makes a worktree at `path` and runs `finish` on it. Until both are done
    /// it counts as gone; if one fails, its files and record go. A worktree there
    /// that is gone or half made goes first.
    pub(super) fn add_worktree(
        &self,
        path: &Path,
        checkout: Checkout<'_>,
        finish: impl FnOnce() -> Result<(), WorktreeError>,
    ) -> Result<(), WorktreeError> {
        self.forget(path)?;
        let (start, new_branch) = match checkout {
            Checkout::NewBranch(branch, start) => {
                let commit = format!("{start}^{{commit}}");
                let args = ["rev-parse", "--verify", "--end-of-options", &commit];
                let was_there = self.has_branch(branch);
                let start = self.repo().run(&args)?;
                if let Some(id) = branch.strip_prefix(BRANCH_PREFIX).filter(|_| !was_there) {
                    self.copy_start(id, &start)?;
                }
                (start, (!was_there).then_some(branch))
            }
            Checkout::Branch(start) | Checkout::Detached(start) => (start.to_owned(), None),
        };
        let made = self.make(path, checkout, &start, finish);
        if made.is_err() {
            // The first error says more than one of these.
            let _ = self.forget(path);
            if let Some(branch) = new_branch {
                // Only while it is where it was made.
                let full = format!("refs/heads/{branch}");
                let _ = self.repo().run(&["update-ref", "-d", &full, &start]);
            }
        }
        made
    }

    fn has_branch(&self, branch: &str) -> bool {
        let full = format!("refs/heads/{branch}");
        let args = ["show-ref", "--verify", "--quiet", &full];
        self.repo().run(&args).is_ok()
    }

    fn make(
        &self,
        path: &Path,
        checkout: Checkout<'_>,
        start: &str,
        finish: impl FnOnce() -> Result<(), WorktreeError>,
    ) -> Result<(), WorktreeError> {
        let _making = RECORDS.read().unwrap_or_else(PoisonError::into_inner);
        self.create_records_dir()?;
        let path = path.to_string_lossy();
        let mut add = vec!["worktree", "add", "--quiet", "--lock", "--reason", MAKING];
        match checkout {
            Checkout::NewBranch(branch, _) => {
                leftovers::clear_branch(&self.common_dir, branch)?;
                add.extend(["-b", branch]);
            }
            Checkout::Branch(branch) => leftovers::clear_branch(&self.common_dir, branch)?,
            Checkout::Detached(_) => add.push("--detach"),
        }
        self.repo()
            .run(&[&add[..], &["--", &path, start]].concat())?;
        finish()?;
        self.repo().run(&["worktree", "unlock", "--", &path])?;
        Ok(())
    }

    /// Makes the directory of the records, which git deletes with the last one.
    fn create_records_dir(&self) -> Result<(), WorktreeError> {
        let dir = self.records_dir();
        match fs::create_dir(&dir) {
            Err(_) if dir.is_dir() => Ok(()),
            made => Ok(made?),
        }
    }

    /// Removes the record of the worktree at `path` when that is gone, and
    /// one that is half made with its files. Any other stays, and so does one
    /// that somebody locked.
    pub(super) fn forget(&self, path: &Path) -> Result<(), WorktreeError> {
        let _alone = alone();
        let Some(record) = self.record_of(path) else {
            return Ok(());
        };
        match lock_reason(&record)?.as_deref() {
            Some(MAKING) => delete(path)?,
            None if is_gone(path)? => {}
            _ => return Ok(()),
        }
        Ok(delete(&record)?)
    }

    /// Removes the files of `worktree` and its record. The directory gets
    /// another name first: stopped after that, it counts as gone, never as a
    /// whole one whose files the agent deleted.
    pub(super) fn take_away(&self, worktree: &AgentWorktree) -> Result<(), WorktreeError> {
        let _alone = alone();
        let id = || worktree.id.clone();
        let record = self
            .record_of(&worktree.path)
            .ok_or_else(|| WorktreeError::Gone(id()))?;
        if let Some(reason) = lock_reason(&record)? {
            return Err(WorktreeError::Locked { id: id(), reason });
        }
        self.delete_removed();
        let away = (0..MOST_REMOVALS_LEFT)
            .map(|n| self.base.join(format!("{REMOVING_PREFIX}{}-{n}", id())))
            .find(|away| fs::symlink_metadata(away).is_err())
            .ok_or(ErrorKind::AlreadyExists)
            .map_err(io::Error::from)?;
        fs::rename(&worktree.path, &away)?;
        delete(&record)?;
        Ok(delete(&away)?)
    }

    /// Deletes what removals that were stopped left.
    fn delete_removed(&self) {
        for entry in fs::read_dir(&self.base).into_iter().flatten().flatten() {
            let removed = entry
                .file_name()
                .to_string_lossy()
                .starts_with(REMOVING_PREFIX);
            if removed && let Err(err) = delete(&entry.path()) {
                let path = entry.path();
                eprintln!(
                    "ruvi-harnessd: `{}` can't be deleted: {err}",
                    path.display()
                );
            }
        }
    }

    /// Removes the worktree at `path`, which holds nothing of the user's, and
    /// its record.
    pub(super) fn delete_scratch(&self, path: &Path) -> Result<(), WorktreeError> {
        let _alone = alone();
        delete(path)?;
        if let Some(record) = self.record_of(path) {
            delete(&record)?;
        }
        Ok(())
    }

    /// Makes the directory of this project's worktrees.
    pub(super) fn create_base(&self) -> Result<(), WorktreeError> {
        Ok(ensure_private_dir(&self.base)?)
    }
}
