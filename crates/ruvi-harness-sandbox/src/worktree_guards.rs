//! What covers a worktree in a sandbox, so that its program can't change what
//! runs later outside, or read a secret.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::env_guards::collect_dot_env_guards;
use crate::path_guard::PathEscapeError;
use crate::request::Mount;
use crate::secret_index::WorktreeSecretIndex;
use crate::zone_specs::{
    PROTECTED_WORKTREE_DIRS, PROTECTED_WORKTREE_FILES, SandboxError, StubGuard, WORKTREE_DOT_GIT,
};

pub(crate) const DEV_NULL: &str = "/dev/null";

pub(crate) fn collect_worktree_guards(
    mounts: &mut BTreeMap<PathBuf, Mount>,
    worktree: &Path,
    git_link: &Path,
    canary_env_file: Option<&Path>,
    secret_index: Option<&WorktreeSecretIndex>,
) -> Result<StubGuard, SandboxError> {
    let mut guard = StubGuard::default();
    let dot_git = worktree.join(WORKTREE_DOT_GIT);
    if !check_not_symlink(worktree, &dot_git)? {
        guard.push_absent_file(dot_git.clone());
    }
    mounts.insert(dot_git, Mount::read_only(git_link));
    for rel in PROTECTED_WORKTREE_DIRS {
        let dest = worktree.join(rel);
        if check_not_symlink(worktree, &dest)? {
            mounts.insert(dest.clone(), Mount::read_only(dest));
        } else {
            guard.push_absent_dir(dest.clone());
            mounts.insert(dest, Mount::nothing());
        }
    }
    for rel in PROTECTED_WORKTREE_FILES {
        let dest = worktree.join(rel);
        if check_not_symlink(worktree, &dest)? {
            mounts.insert(dest.clone(), Mount::read_only(dest));
        } else {
            guard.push_absent_file(dest.clone());
            mounts.insert(dest, Mount::read_only(DEV_NULL));
        }
    }
    collect_dot_env_guards(mounts, &mut guard, worktree, canary_env_file, secret_index)?;
    Ok(guard)
}

pub(crate) fn check_not_symlink(worktree: &Path, candidate: &Path) -> Result<bool, SandboxError> {
    match fs::symlink_metadata(candidate) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(SandboxError::PathEscape(PathEscapeError::EscapesRoot {
                candidate: candidate.to_path_buf(),
                root: worktree.to_path_buf(),
            }))
        }
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(SandboxError::Io(err)),
    }
}

#[cfg(test)]
pub(crate) fn collect_worktree_guards_for_test(
    worktree: &Path,
    git_link: &Path,
    canary_env_file: Option<&Path>,
) -> Result<StubGuard, SandboxError> {
    collect_worktree_guards(
        &mut BTreeMap::new(),
        worktree,
        git_link,
        canary_env_file,
        None,
    )
}
