//! Masks `.env` and `.envrc` secret files in the worktree for Zones A and C.
//!
//! The top-level `.env` shows its canary overlay. Every other secret file, at
//! any depth, shows nothing.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::path_guard::PathEscapeError;
use crate::request::Mount;
use crate::secret_index::WorktreeSecretIndex;
use crate::worktree_guards::{DEV_NULL, check_not_symlink};
use crate::zone_specs::{
    SandboxError, StubGuard, WORKTREE_DOT_ENV, WORKTREE_DOT_ENVRC, WORKTREE_DOT_GIT,
};

/// Files that hold secrets, also with a suffix (`.env.local`, `.envrc.private`).
const SECRET_ENV_NAMES: [&str; 2] = [WORKTREE_DOT_ENV, WORKTREE_DOT_ENVRC];
/// Non-secret template suffixes that remain readable inside sandboxes.
const ALLOWED_ENV_TEMPLATE_SUFFIXES: &[&str] = &["example", "sample", "template"];

/// Mounts a mask over every `.env` secret file of `worktree`.
pub(crate) fn collect_dot_env_guards(
    mounts: &mut BTreeMap<PathBuf, Mount>,
    guard: &mut StubGuard,
    worktree: &Path,
    canary_env_file: Option<&Path>,
    secret_index: Option<&WorktreeSecretIndex>,
) -> Result<(), SandboxError> {
    let secrets = match secret_index {
        Some(index) => index.secret_env_files(worktree)?,
        None => secret_env_files(worktree)?,
    };
    for (path, is_dir) in secrets {
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_secret_env_name)
        {
            continue;
        }
        if path.parent() == Some(worktree) && !check_not_symlink(worktree, &path)? {
            continue;
        }
        let mask = if is_dir {
            Mount::nothing()
        } else {
            Mount::read_only(DEV_NULL)
        };
        mounts.insert(path, mask);
    }
    let dot_env = worktree.join(WORKTREE_DOT_ENV);
    let exists = check_not_symlink(worktree, &dot_env)?;
    let dot_envrc = worktree.join(WORKTREE_DOT_ENVRC);
    let _ = check_not_symlink(worktree, &dot_envrc)?;
    if let Some(canary) = canary_env_file {
        if !exists {
            guard.push_absent_file(dot_env.clone());
        }
        mounts.insert(dot_env, Mount::read_only(canary));
    }
    Ok(())
}

/// Whether a file of this name holds secrets: `.env`, `.envrc` and those with
/// a suffix, except templates such as `.env.example`.
#[must_use]
pub fn is_secret_env_name(name: &str) -> bool {
    SECRET_ENV_NAMES
        .iter()
        .filter_map(|secret| name.strip_prefix(secret))
        .any(|rest| {
            rest.is_empty()
                || rest.strip_prefix('.').is_some_and(|suffix| {
                    !ALLOWED_ENV_TEMPLATE_SUFFIXES
                        .iter()
                        .any(|allowed| suffix.eq_ignore_ascii_case(allowed))
                })
        })
}

/// Every secret file below `worktree`, and whether it is a directory.
///
/// Links are never followed. One below the top level needs no mask: its target
/// is either masked itself, outside the sandbox, or readable anyway. A
/// directory that cannot be read is an error, because it could hide a file.
pub(crate) fn secret_env_files(worktree: &Path) -> Result<Vec<(PathBuf, bool)>, SandboxError> {
    let mut found = Vec::new();
    let mut pending = vec![worktree.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // Removed since it was listed, by the agent or a build.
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
            let name = entry.file_name();
            let secret = name.to_str().is_some_and(is_secret_env_name);
            if secret && kind.is_symlink() && dir == worktree {
                return Err(SandboxError::PathEscape(PathEscapeError::EscapesRoot {
                    candidate: entry.path(),
                    root: worktree.to_path_buf(),
                }));
            }
            if secret && !kind.is_symlink() {
                found.push((entry.path(), kind.is_dir()));
            } else if kind.is_dir() && name != WORKTREE_DOT_GIT {
                pending.push(entry.path());
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
#[path = "env_guards_tests.rs"]
mod tests;
