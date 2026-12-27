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

use collective::private_fs::create_private_dir;

use super::{
    AgentWorktree, DOT_GIT, GIT_WORKTREES_DIR, GITDIR_FILE, WorktreeError, WorktreeStore, leftovers,
};

/// Read while a worktree is made, written to remove one or its record.
static RECORDS: RwLock<()> = RwLock::new(());

/// The reason of Git's lock on a worktree that is being made.
pub(super) const MAKING: &str = "ruvi-harness: being made";
/// The file of a record that locks its worktree, and holds the reason.
const LOCKED_FILE: &str = "locked";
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

/// Deletes the directory `path`, if it is there.
fn delete(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

impl WorktreeStore {
    /// The git directory whose `gitdir` file names the `.git` of the worktree
    /// at `path`.
    pub(crate) fn record_of(&self, path: &Path) -> Option<PathBuf> {
        let wanted = canonical(&path.join(DOT_GIT));
        let entries = fs::read_dir(self.records_dir()).ok()?;
        entries.flatten().map(|e| e.path()).find(|entry| {
            fs::read_to_string(entry.join(GITDIR_FILE))
                .is_ok_and(|text| canonical(Path::new(text.trim_end())) == wanted)
        })
    }

    /// [`Self::record_of`] a worktree that is there and was made to the end.
    pub(super) fn whole_record_of(&self, path: &Path) -> Option<PathBuf> {
        self.record_of(path).filter(|record| {
            path.join(DOT_GIT).exists()
                && lock_reason(record).is_ok_and(|reason| reason.as_deref() != Some(MAKING))
        })
    }

    fn records_dir(&self) -> PathBuf {
        self.common_dir.join(GIT_WORKTREES_DIR)
    }

    /// Makes a worktree at `path` and runs `finish` on it. Until both are done
    /// it counts as gone; if one fails, nothing of it stays. A worktree there
    /// that is gone or half made goes first.
    pub(super) fn add_worktree(
        &self,
        path: &Path,
        checkout: Checkout<'_>,
        finish: impl FnOnce() -> Result<(), WorktreeError>,
    ) -> Result<(), WorktreeError> {
        self.forget(path)?;
        let start = match checkout {
            Checkout::NewBranch(_, start) => {
                let commit = format!("{start}^{{commit}}");
                let args = ["rev-parse", "--verify", "--end-of-options", &commit];
                self.repo().run(&args)?
            }
            Checkout::Branch(start) | Checkout::Detached(start) => start.to_owned(),
        };
        let made = self.make(path, checkout, &start, finish);
        if made.is_err() {
            // The first error says more than one of these.
            let _ = self.forget(path);
            if let Checkout::NewBranch(branch, _) = checkout {
                // Only while it is where it was made.
                let full = format!("refs/heads/{branch}");
                let _ = self.repo().run(&["update-ref", "-d", &full, &start]);
            }
        }
        made
    }

    fn make(
        &self,
        path: &Path,
        checkout: Checkout<'_>,
        start: &str,
        finish: impl FnOnce() -> Result<(), WorktreeError>,
    ) -> Result<(), WorktreeError> {
        let _making = RECORDS.read().unwrap_or_else(PoisonError::into_inner);
        let records = self.records_dir();
        if !records.is_dir() {
            fs::create_dir(&records).map_err(|_| WorktreeError::NoRecords(records))?;
        }
        let path = path.to_string_lossy();
        let mut add = vec!["worktree", "add", "--quiet", "--lock", "--reason", MAKING];
        match checkout {
            Checkout::NewBranch(branch, _) => {
                leftovers::clear_branch(&self.common_dir, branch)?;
                add.extend(["-b", branch]);
            }
            Checkout::Branch(_) => {}
            Checkout::Detached(_) => add.push("--detach"),
        }
        self.repo()
            .run(&[&add[..], &["--", &path, start]].concat())?;
        finish()?;
        self.repo().run(&["worktree", "unlock", "--", &path])?;
        Ok(())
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
            None if !path.join(DOT_GIT).exists() => {}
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
        Ok(create_private_dir(&self.base)?)
    }
}
