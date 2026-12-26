//! An agent's private home (harness ADR `0016`): read-only, with the files
//! the user placed in it and the few directories the agent may write.

use std::fs::{self, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::agents_launch::LaunchError;
use crate::config_backends::{BackendConfig, expand_home};

/// Owner-only permissions for an agent's directories.
pub(crate) const PRIVATE_DIR_MODE: u32 = 0o700;
/// Owner-only permissions for the mount points of home files.
pub(crate) const PRIVATE_FILE_MODE: u32 = 0o600;

/// Permissions of the files a driver fixes. The read-only mount is what keeps
/// the agent from changing them.
const FIXED_FILE_MODE: u32 = 0o400;

/// How the sandbox mounts an agent's home.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AgentHome {
    /// The home itself, then each home file, as `(source, destination)`.
    pub read_only: Vec<(PathBuf, PathBuf)>,
    /// Directories in the home that stay writable, as `(source,
    /// destination)`: what the agent keeps there outlives its home.
    pub writable: Vec<(PathBuf, PathBuf)>,
}

/// Fills `home`, an empty private directory, with the files the driver fixes,
/// a mount point for each home file and the writable directories, which are kept in `memory`.
pub(crate) fn prepare(
    config: &BackendConfig,
    home: &Path,
    memory: &Path,
) -> Result<AgentHome, LaunchError> {
    for file in &config.home_fixed {
        let dest = home.join(&file.target);
        write_fixed(&dest, &file.text).map_err(|err| LaunchError::HomeFile(dest.clone(), err))?;
    }
    let mut read_only = vec![(home.to_path_buf(), home.to_path_buf())];
    for file in &config.home_files {
        let source = expand_home(&file.source);
        let dest = home.join(&file.target);
        mount_point(&source, &dest).map_err(|err| LaunchError::HomeFile(source.clone(), err))?;
        read_only.push((source, dest));
    }
    let mut writable = Vec::new();
    for dir in &config.home_writable {
        let (source, dest) = (memory.join(kept_name(dir)), home.join(dir));
        for dir in [&source, &dest] {
            ensure_private_dir(dir).map_err(|err| LaunchError::HomeFile(dir.clone(), err))?;
        }
        writable.push((source, dest));
    }
    Ok(AgentHome {
        read_only,
        writable,
    })
}

/// Where the writable directory `dir` is kept: one name, so no part of the
/// path is ever a link an agent made.
fn kept_name(dir: &str) -> String {
    dir.replace('%', "%25").replace('/', "%2F")
}

/// A new file at `dest` with `text`. Fails when something is there already.
fn write_fixed(dest: &Path, text: &str) -> io::Result<()> {
    dest.parent().map_or(Ok(()), ensure_private_dir)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(FIXED_FILE_MODE)
        .open(dest)?
        .write_all(text.as_bytes())
}

/// An empty file at `dest`, which must exist before `bwrap` binds `source`
/// over it. Fails when `source` cannot be found.
fn mount_point(source: &Path, dest: &Path) -> io::Result<()> {
    dest.parent().map_or(Ok(()), ensure_private_dir)?;
    fs::metadata(source)?;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(PRIVATE_FILE_MODE)
        .open(dest)
        .map(drop)
}

/// Creates `dir` for its owner only. Refuses a symlink or a file there.
pub(crate) fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory for agent directory",
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(PRIVATE_DIR_MODE);
            builder.create(dir)?;
            let meta = fs::symlink_metadata(dir)?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory for agent directory",
                ));
            }
        }
        Err(err) => return Err(err),
    }
    fs::set_permissions(dir, Permissions::from_mode(PRIVATE_DIR_MODE))
}

/// Formats [`LaunchError::HomeFile`] with actionable guidance instead of raw OS
/// error text when a configured home file is missing.
pub(crate) fn format_home_file_error(path: &Path, err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound => {
            if path.file_name().and_then(|name| name.to_str()) == Some(".credentials.json") {
                format!(
                    "required credentials file `{}` was not found; run `claude login` to sign in, \
                     or set `home_files = []` and configure `inject` for API-key authentication",
                    path.display()
                )
            } else {
                format!(
                    "required home file `{}` was not found; create the file or remove it from \
                     `home_files` in your agent config",
                    path.display()
                )
            }
        }
        io::ErrorKind::PermissionDenied => {
            format!(
                "cannot access home file `{}`: permission denied",
                path.display()
            )
        }
        _ => format!("cannot place home file `{}`: {err}", path.display()),
    }
}

#[cfg(test)]
#[path = "agent_home_tests.rs"]
mod tests;
