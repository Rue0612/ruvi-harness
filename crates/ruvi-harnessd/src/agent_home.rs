//! An agent's private home (harness ADR `0016`): read-only, with the files
//! its driver fixes and the few directories the agent may write.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use crate::agents_launch::LaunchError;
use crate::config_backends::BackendConfig;
use crate::worktrees::closed;

/// Permissions of the files a driver fixes. The read-only mount is what keeps
/// the agent from changing them.
const FIXED_FILE_MODE: u32 = 0o400;

/// How the sandbox mounts an agent's home.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AgentHome {
    /// The home itself, the files fixed in a writable directory, then its
    /// login's directory, as `(source, destination)`.
    pub read_only: Vec<(PathBuf, PathBuf)>,
    /// Directories in the home that stay writable, as `(source,
    /// destination)`: what the agent keeps there outlives its home.
    pub writable: Vec<(PathBuf, PathBuf)>,
}

/// Fills `home`, an empty private directory, with the files the driver fixes
/// and the writable directories, which are kept in `memory`.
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
    let mut writable = Vec::new();
    for dir in &config.home_writable {
        let (source, dest) = (memory.join(kept_name(dir)), home.join(dir));
        for dir in [&source, &dest] {
            ensure_private_dir(dir).map_err(|err| LaunchError::HomeFile(dir.clone(), err))?;
        }
        writable.push((source, dest));
    }
    for file in &config.home_fixed {
        let Some(dir) = config.writable_dir_of(&file.target) else {
            continue;
        };
        let dest = home.join(&file.target);
        if let Some(name) = dest.file_name() {
            let point = memory.join(kept_name(dir)).join(name);
            make_mount_point(&point).map_err(|err| LaunchError::HomeFile(point.clone(), err))?;
        }
        read_only.push((dest.clone(), dest));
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

/// Makes sure a file is at `point`, in a kept writable directory, to mount a
/// fixed file on. An earlier agent may have left a link or a directory there.
/// A file stays: deleting it would take the mount from a sandbox that has one.
fn make_mount_point(point: &Path) -> io::Result<()> {
    match fs::symlink_metadata(point) {
        Ok(found) if found.is_file() => return Ok(()),
        Ok(_) => closed::delete(point)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    write_fixed(point, "")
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

#[cfg(test)]
#[path = "agent_home_tests.rs"]
mod tests;
