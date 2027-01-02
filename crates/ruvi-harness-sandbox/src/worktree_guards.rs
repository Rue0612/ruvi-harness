//! What covers a worktree in a sandbox, so that its program can't change what
//! runs later outside, or read a secret.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::env_guards::{collect_dot_env_guards, is_secret_env_name};
use crate::path_guard::PathEscapeError;
use crate::request::Mount;
use crate::zone_specs::{
    PROTECTED_WORKTREE_DIRS, PROTECTED_WORKTREE_FILES, SandboxError, StubGuard, WORKTREE_DOT_GIT,
};

pub(crate) const DEV_NULL: &str = "/dev/null";

pub(crate) fn collect_worktree_guards(
    mounts: &mut BTreeMap<PathBuf, Mount>,
    worktree: &Path,
    git_link: &Path,
    canary_env_file: Option<&Path>,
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
    collect_nested_guards(mounts, worktree)?;
    collect_dot_env_guards(mounts, &mut guard, worktree, canary_env_file)?;
    Ok(guard)
}

/// Mounts read-only guards over any nested protected directories or files
/// inside `worktree`. Symlinks and `.git` directories are skipped safely.
fn collect_nested_guards(
    mounts: &mut BTreeMap<PathBuf, Mount>,
    worktree: &Path,
) -> Result<(), SandboxError> {
    let mut pending = vec![worktree.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(SandboxError::Io(err)),
        };
        for entry in entries {
            let entry = entry.map_err(SandboxError::Io)?;
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(SandboxError::Io(err)),
            };
            if kind.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str == WORKTREE_DOT_GIT {
                continue;
            }
            let path = entry.path();
            if dir != worktree {
                if kind.is_dir() && PROTECTED_WORKTREE_DIRS.contains(&name_str) {
                    mounts.insert(path.clone(), Mount::read_only(path));
                    continue;
                }
                if !kind.is_dir() && PROTECTED_WORKTREE_FILES.contains(&name_str) {
                    mounts.insert(path.clone(), Mount::read_only(path));
                    continue;
                }
            }
            if kind.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(())
}

/// Whether sandboxes hide `path`, relative to the worktree, or keep it from
/// being changed. What isn't a plain path inside the worktree counts as such.
#[must_use]
pub fn is_guarded_in_worktree(path: &Path) -> bool {
    let mut empty = true;
    for part in path.components() {
        let Component::Normal(name) = part else {
            return true;
        };
        let Some(name) = name.to_str() else {
            return true;
        };
        let protected =
            PROTECTED_WORKTREE_DIRS.contains(&name) || PROTECTED_WORKTREE_FILES.contains(&name);
        if name == WORKTREE_DOT_GIT || is_secret_env_name(name) || protected {
            return true;
        }
        empty = false;
    }
    empty
}

/// Puts `source` read-only at `dest`, which must be in `worktree` and not
/// under one of its guards.
pub(crate) fn fix_file(
    mounts: &mut BTreeMap<PathBuf, Mount>,
    worktree: &Path,
    source: &Path,
    dest: &Path,
) -> Result<(), SandboxError> {
    let guarded = dest
        .strip_prefix(worktree)
        .map_or(true, is_guarded_in_worktree)
        || dest.ancestors().any(|path| mounts.contains_key(path));
    if guarded {
        return Err(SandboxError::FixedFile(dest.to_path_buf()));
    }
    mounts.insert(dest.to_path_buf(), Mount::read_only(source));
    Ok(())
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
    collect_worktree_guards(&mut BTreeMap::new(), worktree, git_link, canary_env_file)
}

#[cfg(test)]
#[path = "worktree_guards_tests.rs"]
mod tests;
