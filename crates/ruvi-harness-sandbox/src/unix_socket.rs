//! Unix sockets at paths of any length (decision `0025`).
//!
//! The kernel takes about a hundred bytes of path for a socket (107 on Linux,
//! 103 on macOS), and a long home or project name needs more. On Linux such a
//! socket is reached through its own directory, opened first and named by
//! `/proc/self/fd`: same file, same place, same permissions.

#![cfg(unix)]

use std::fs;
use std::io;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::Path;

/// Names the files this process has open, by number.
#[cfg(target_os = "linux")]
const OPEN_FILES_DIR: &str = "/proc/self/fd";

/// Failure checking or removing an existing path before binding a Unix socket.
#[derive(Debug, thiserror::Error)]
pub enum StaleSocketError {
    /// Existing path at the socket location is not a Unix socket.
    #[error("refusing to replace non-socket path")]
    NotASocket,
    /// Another live listener is already accepting connections on the socket.
    #[error("socket is already active")]
    AlreadyInUse,
    /// Underlying OS I/O error.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Binds a listener to `path`, whose directory must exist.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    with_path_that_fits(path, |path| UnixListener::bind(path))
}

/// Connects to the socket at `path`.
pub fn connect(path: &Path) -> io::Result<UnixStream> {
    with_path_that_fits(path, |path| UnixStream::connect(path))
}

/// Removes a stale Unix socket at `path` if one is present.
///
/// Returns `Ok(())` when `path` does not exist or when a dead socket is
/// removed. Rejects non-sockets (including symlinks) with
/// [`StaleSocketError::NotASocket`] and live listeners with
/// [`StaleSocketError::AlreadyInUse`].
pub fn cleanup_stale_socket(path: &Path) -> Result<(), StaleSocketError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(StaleSocketError::Io(err)),
    };
    if !meta.file_type().is_socket() {
        return Err(StaleSocketError::NotASocket);
    }
    if connect(path).is_ok() {
        return Err(StaleSocketError::AlreadyInUse);
    }
    fs::remove_file(path)?;
    Ok(())
}

/// Fails when no socket can be reached at `path` on this system, so that
/// nothing has to be made before that is known.
pub fn check_path(path: &Path) -> io::Result<()> {
    if fits(path) || fits_through_directory(path) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "the socket path `{}` is too long for this system ({} bytes)",
            path.display(),
            path.as_os_str().len()
        ),
    ))
}

/// Whether the kernel takes `path` as the address of a socket.
fn fits(path: &Path) -> bool {
    SocketAddr::from_pathname(path).is_ok()
}

fn with_path_that_fits<T>(path: &Path, open: impl Fn(&Path) -> io::Result<T>) -> io::Result<T> {
    check_path(path)?;
    if fits(path) {
        return open(path);
    }
    through_directory(path, open)
}

#[cfg(target_os = "linux")]
fn fits_through_directory(path: &Path) -> bool {
    in_open_directory(i32::MAX, path).is_some_and(|short| fits(&short))
}

#[cfg(not(target_os = "linux"))]
fn fits_through_directory(_path: &Path) -> bool {
    false
}

/// The file `path` names, in its directory opened as the file number `dir`.
#[cfg(target_os = "linux")]
fn in_open_directory(dir: i32, path: &Path) -> Option<std::path::PathBuf> {
    let name = path.file_name()?;
    Some(Path::new(OPEN_FILES_DIR).join(dir.to_string()).join(name))
}

/// Runs `open` on `path` through its directory. A directory that is a link is
/// refused, and one swapped after it was opened no longer matters.
#[cfg(target_os = "linux")]
fn through_directory<T>(path: &Path, open: impl Fn(&Path) -> io::Result<T>) -> io::Result<T> {
    use std::os::fd::AsRawFd;

    use rustix::fs::{Mode, OFlags};

    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = rustix::fs::open(parent, flags, Mode::empty())?;
    let short = in_open_directory(dir.as_raw_fd(), path).ok_or(io::ErrorKind::InvalidInput)?;
    open(&short)
}

/// Never reached: [`check_path`] refuses what doesn't fit.
#[cfg(not(target_os = "linux"))]
fn through_directory<T>(_path: &Path, _open: impl Fn(&Path) -> io::Result<T>) -> io::Result<T> {
    Err(io::ErrorKind::InvalidInput.into())
}

#[cfg(test)]
#[path = "unix_socket_tests.rs"]
mod tests;
