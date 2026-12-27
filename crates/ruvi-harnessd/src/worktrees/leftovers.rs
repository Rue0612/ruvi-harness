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

/// The records this process has used.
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
    /// Git run against the files at `path`, whose record is `record`.
    pub(super) fn git_of(&self, record: &Path, path: &Path) -> Result<Git, WorktreeError> {
        let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
        if !used.contains(record) {
            clear(&self.common_dir, record)?;
            used.insert(record.to_path_buf());
        }
        Ok(Git::in_worktree(record, path))
    }
}

/// Removes the locks in `record` and the one of the agent's branch it is on.
fn clear(common_dir: &Path, record: &Path) -> io::Result<()> {
    clear_dir(record)?;
    let table = record.join(REFTABLE_DIR);
    if table.is_dir() {
        clear_dir(&table)?;
    }
    let head = fs::read_to_string(record.join(HEAD_FILE))?;
    match head.trim_end().strip_prefix(HEAD_ON_BRANCH) {
        Some(branch) => clear_branch(common_dir, branch),
        None => Ok(()),
    }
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

/// Removes the lock of `branch`, if it is an agent's.
pub(super) fn clear_branch(common_dir: &Path, branch: &str) -> io::Result<()> {
    let id = branch.strip_prefix(BRANCH_PREFIX);
    if !id.is_some_and(super::is_agent_id) {
        return Ok(());
    }
    remove(
        &common_dir
            .join(BRANCHES_DIR)
            .join(format!("{branch}{LOCK_SUFFIX}")),
    )
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}
