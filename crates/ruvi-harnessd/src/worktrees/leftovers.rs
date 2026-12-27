//! The locks of a git that was killed. Git never removes them, and every later
//! command on that worktree or branch would fail.
//!
//! One daemon at a time works on these worktrees. So before the first command
//! of this process on one of them, a lock there is of a git that is gone; after
//! it, a lock can be of one that runs, and stays.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::{BRANCH_PREFIX, WorktreeError, WorktreeStore};
use crate::git::Git;

/// The records, branches and agents' Git directories this process has used.
static USED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// What git adds to a file's name to lock it.
pub(super) const LOCK_SUFFIX: &str = ".lock";
/// File in a record that names its branch.
const HEAD_FILE: &str = "HEAD";
/// Start of that file, when it is on an agent's branch.
const HEAD_ON_BRANCH: &str = "ref: refs/heads/";
/// Directory of a record's own refs, in a repository with git's newer format.
const REFTABLE_DIR: &str = "reftable";
/// Directory of the branches, inside the git directory.
const BRANCHES_DIR: &str = "refs/heads";

impl WorktreeStore {
    /// Git run against the files at `path`, whose record is `record`. The first
    /// time, it removes the locks in the record and the one of its agent's branch.
    pub(super) fn git_of(&self, record: &Path, path: &Path) -> Result<Git, WorktreeError> {
        let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
        first_use(&mut used, record, |used| {
            clear_dir(record)?;
            let table = record.join(REFTABLE_DIR);
            if table.is_dir() {
                clear_dir(&table)?;
            }
            let head = fs::read_to_string(record.join(HEAD_FILE))?;
            match head.trim_end().strip_prefix(HEAD_ON_BRANCH) {
                Some(branch) => clear_branch_of(used, &self.common_dir, branch),
                None => Ok(()),
            }
        })?;
        drop(used);
        Ok(Git::in_worktree(record, path))
    }
}

/// Runs `then` if this process did not use `path` yet. Any other use of it waits.
pub(super) fn before_first_use(
    path: &Path,
    then: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
    first_use(&mut used, path, |_| then())
}

fn first_use(
    used: &mut BTreeSet<PathBuf>,
    path: &Path,
    then: impl FnOnce(&mut BTreeSet<PathBuf>) -> io::Result<()>,
) -> io::Result<()> {
    if !used.contains(path) {
        then(used)?;
        used.insert(path.to_path_buf());
    }
    Ok(())
}

/// Forgets what was used in `dir`, as a daemon that starts again.
#[cfg(test)]
pub(super) fn start_again(dir: &Path) {
    let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
    used.retain(|path| !path.starts_with(dir));
}

fn clear_dir(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().ends_with(LOCK_SUFFIX) {
            remove(&entry.path())?;
        }
    }
    Ok(())
}

/// Removes the lock of `branch`, if it is an agent's and this process did not
/// use it yet.
pub(super) fn clear_branch(common_dir: &Path, branch: &str) -> io::Result<()> {
    let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
    clear_branch_of(&mut used, common_dir, branch)
}

fn clear_branch_of(
    used: &mut BTreeSet<PathBuf>,
    common_dir: &Path,
    branch: &str,
) -> io::Result<()> {
    let id = branch.strip_prefix(BRANCH_PREFIX);
    if !id.is_some_and(super::is_agent_id) {
        return Ok(());
    }
    let path = common_dir.join(BRANCHES_DIR).join(branch);
    let mut lock = path.clone().into_os_string();
    lock.push(LOCK_SUFFIX);
    first_use(used, &path, |_| remove(Path::new(&lock)))
}

/// Removes `file`, if it is there. With git's newer format of refs, the
/// directory of the branches is a file.
fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(err) if ![ErrorKind::NotFound, ErrorKind::NotADirectory].contains(&err.kind()) => {
            Err(err)
        }
        _ => Ok(()),
    }
}
