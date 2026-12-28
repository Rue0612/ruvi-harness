//! The locks of a git that was killed. Git never removes them, and every later
//! command on that worktree or branch would fail.
//!
//! One daemon at a time works on these worktrees. So before the first command
//! of this process on one of them, a lock there is of a git that is gone; after
//! it, a lock can be of one that runs, and stays. It also stays while a git that
//! someone else started works there; then the next use looks again.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::agent_git::{HALF_PACK_PREFIX, PACK_DIR};
use super::{BRANCH_PREFIX, WorktreeError, WorktreeStore, live, records};
use crate::git::Git;

/// The records, branches and agents' Git directories this process has used.
static USED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// What git adds to a file's name to lock it.
pub(super) const LOCK_SUFFIX: &str = ".lock";
/// File in a record that names its branch.
const HEAD_FILE: &str = "HEAD";
/// Start of that file, when it is on an agent's branch.
const HEAD_ON_BRANCH: &str = "ref: refs/heads/";
/// Directories of the refs that say where agents started and got to.
const OWN_REF_DIRS: &[&str] = &["refs/ruvi", "refs/ruvi/start", "refs/ruvi/kept"];
/// Directory of the branches, inside the git directory.
const BRANCHES_DIR: &str = "refs/heads";

impl WorktreeStore {
    /// Git run against the files at `path`, whose record is `record`. The first
    /// time, it removes the locks in the record and the one of its agent's branch.
    pub(super) fn git_of(&self, record: &Path, path: &Path) -> Result<Git, WorktreeError> {
        let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
        first_use(&mut used, record, |used| {
            let mut clear = clear_dir(record, &self.common_dir, Some(path))?;
            let head = fs::read_to_string(record.join(HEAD_FILE))?;
            if let Some(branch) = head.trim_end().strip_prefix(HEAD_ON_BRANCH) {
                clear &= clear_branch_of(used, &self.common_dir, branch, Some(path))?;
            }
            Ok(clear)
        })?;
        drop(used);
        Ok(Git::in_worktree(record, path))
    }
}

/// Runs `then` if this process did not use `path` yet. Any other use of it waits.
/// `then` answers whether it is done, or has to run again the next time.
pub(super) fn before_first_use(
    path: &Path,
    then: impl FnOnce() -> io::Result<bool>,
) -> io::Result<()> {
    let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
    first_use(&mut used, path, |_| then())?;
    Ok(())
}

fn first_use(
    used: &mut BTreeSet<PathBuf>,
    path: &Path,
    then: impl FnOnce(&mut BTreeSet<PathBuf>) -> io::Result<bool>,
) -> io::Result<bool> {
    let done = used.contains(path) || then(used)?;
    if done {
        used.insert(path.to_path_buf());
    }
    Ok(done)
}

/// Forgets what was used in `dir`, as a daemon that starts again.
#[cfg(test)]
pub(super) fn start_again(dir: &Path) {
    let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
    used.retain(|path| !path.starts_with(dir));
}

/// Removes what a git that is gone left in the repository `common_dir` itself:
/// its locks and the packs it did not finish.
pub(super) fn clear_own(common_dir: &Path) -> io::Result<()> {
    before_first_use(common_dir, || {
        let mut clear = clear_dir(common_dir, common_dir, None)?;
        for entry in fs::read_dir(common_dir.join(PACK_DIR))? {
            let entry = entry?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(HALF_PACK_PREFIX)
            {
                clear &= remove(&entry.path(), common_dir, None)?;
            }
        }
        for dir in OWN_REF_DIRS {
            match clear_dir(&common_dir.join(dir), common_dir, None) {
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                cleared => clear &= cleared?,
            }
        }
        Ok(clear)
    })
}

/// Answers whether no lock is left in `dir`, for the worktree at `path`.
fn clear_dir(dir: &Path, common_dir: &Path, path: Option<&Path>) -> io::Result<bool> {
    let mut clear = true;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().ends_with(LOCK_SUFFIX) {
            clear &= remove(&entry.path(), common_dir, path)?;
        }
    }
    Ok(clear)
}

/// Removes the lock of `branch`, if it is an agent's and this process did not
/// use it yet.
pub(super) fn clear_branch(common_dir: &Path, branch: &str) -> io::Result<()> {
    let mut used = USED.lock().unwrap_or_else(PoisonError::into_inner);
    clear_branch_of(&mut used, common_dir, branch, None)?;
    Ok(())
}

fn clear_branch_of(
    used: &mut BTreeSet<PathBuf>,
    common_dir: &Path,
    branch: &str,
    worktree: Option<&Path>,
) -> io::Result<bool> {
    let id = branch.strip_prefix(BRANCH_PREFIX);
    if !id.is_some_and(super::is_agent_id) {
        return Ok(true);
    }
    let path = common_dir.join(BRANCHES_DIR).join(branch);
    let mut lock = path.clone().into_os_string();
    lock.push(LOCK_SUFFIX);
    first_use(used, &path, |_| {
        remove(Path::new(&lock), common_dir, worktree)
    })
}

/// Removes `lock`, if it is there and no git works in the project or in a worktree
/// of it, such as the one at `worktree`. Answers whether it is gone. With git's
/// newer format of refs, the directory of the branches is a file.
fn remove(lock: &Path, common_dir: &Path, worktree: Option<&Path>) -> io::Result<bool> {
    let gone =
        |err: &io::Error| [ErrorKind::NotFound, ErrorKind::NotADirectory].contains(&err.kind());
    let owner = match fs::symlink_metadata(lock) {
        Err(err) if gone(&err) => return Ok(true),
        found => found?.uid(),
    };
    // From any of them, git can lock what belongs to another one.
    let others = records::worktrees_of(common_dir);
    let known = [Some(common_dir), worktree];
    let known = known.into_iter().flatten();
    let places: Vec<_> = known.chain(others.iter().map(PathBuf::as_path)).collect();
    if live::git_works_in(&places, owner) {
        return Ok(false);
    }
    match fs::remove_file(lock) {
        Err(err) if !gone(&err) => Err(err),
        _ => Ok(true),
    }
}
