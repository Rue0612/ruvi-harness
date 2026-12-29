//! Unix domain sockets that only this user can connect to: `0600` files in a
//! `0700` directory (harness ADR `0086`).
//!
//! `ruvi-harnessd` binds **zero** TCP ports.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::private_fs;
use ruvi_harness_sandbox::unix_socket::{self, StaleSocketError};

/// Default socket filename inside the daemon's private directory.
pub const DEFAULT_SOCKET_NAME: &str = "daemon.sock";
/// Owner-only directory permissions enforced on the socket parent directory.
pub const SOCKET_DIR_MODE: u32 = 0o700;
/// Owner-only permissions enforced on the bound Unix socket file.
pub const SOCKET_FILE_MODE: u32 = 0o600;

/// Failure binding a local daemon socket.
#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    /// Socket path has no parent directory.
    #[error("daemon socket path `{0}` has no parent directory")]
    InvalidPath(PathBuf),
    /// Existing path at the socket location is not a Unix socket.
    #[error("refusing to replace non-socket path `{0}`")]
    NotASocket(PathBuf),
    /// Another live daemon instance is already listening on the socket.
    #[error("daemon socket `{0}` is already active")]
    AlreadyInUse(PathBuf),
    /// Underlying OS I/O error.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Bound local Unix domain socket for `ruvi-harnessd`.
///
/// Removes the socket file automatically when dropped.
#[derive(Debug)]
pub struct DaemonSocket {
    path: PathBuf,
    listener: UnixListener,
    /// The device and the number of its file.
    file: (u64, u64),
}

impl DaemonSocket {
    /// Hardens the parent directory to `0700`, removes a stale dead socket if
    /// present, binds the Unix listener, and restricts socket permissions to
    /// `0600`.
    pub fn bind(path: impl Into<PathBuf>) -> Result<Self, SocketError> {
        let path = path.into();
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| SocketError::InvalidPath(path.clone()))?;
        unix_socket::check_path(&path)?;
        private_fs::ensure_private_dir(parent)?;
        unix_socket::cleanup_stale_socket(&path).map_err(|err| match err {
            StaleSocketError::NotASocket => SocketError::NotASocket(path.clone()),
            StaleSocketError::AlreadyInUse => SocketError::AlreadyInUse(path.clone()),
            StaleSocketError::Io(io_err) => SocketError::Io(io_err),
        })?;
        let listener = unix_socket::bind(&path)?;
        fs::set_permissions(&path, Permissions::from_mode(SOCKET_FILE_MODE))?;
        let file = file_at(&path)?;
        Ok(Self {
            path,
            listener,
            file,
        })
    }

    /// Filesystem path of the bound socket.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether clients still find this socket at its path. `false` only when
    /// its file is known to be gone or replaced.
    #[must_use]
    pub fn is_in_place(&self) -> bool {
        match file_at(&self.path) {
            Ok(file) => file == self.file,
            Err(err) => err.kind() != io::ErrorKind::NotFound,
        }
    }

    /// Takes the socket's file away: nobody connects any more. One that took
    /// its place stays.
    pub fn remove(&self) {
        if self.is_in_place() {
            let _ = fs::remove_file(&self.path);
        }
    }

    /// Accepts one client. The kernel let it connect, so it is of this user
    /// (harness ADR `0086`).
    ///
    /// # Errors
    /// Nobody can be accepted.
    pub fn accept(&self) -> io::Result<UnixStream> {
        self.listener.accept().map(|(stream, _)| stream)
    }
}

impl Drop for DaemonSocket {
    fn drop(&mut self) {
        self.remove();
    }
}

fn file_at(path: &Path) -> io::Result<(u64, u64)> {
    let file = fs::symlink_metadata(path)?;
    Ok((file.dev(), file.ino()))
}

#[cfg(test)]
#[path = "socket_tests.rs"]
mod tests;
