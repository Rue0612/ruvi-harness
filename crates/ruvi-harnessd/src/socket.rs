//! Local `0700` Unix domain socket listener with Linux `SO_PEERCRED` same-UID
//! verification (Ruvi ADR 0015).
//!
//! By default `ruvi-harnessd` binds **zero** TCP ports and accepts only local
//! Unix connections owned by the same user.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::unix_socket;

/// Default socket filename inside the daemon's private directory.
pub const DEFAULT_SOCKET_NAME: &str = "daemon.sock";
/// Owner-only directory permissions enforced on the socket parent directory.
pub const SOCKET_DIR_MODE: u32 = 0o700;
/// Owner-only permissions enforced on the bound Unix socket file.
pub const SOCKET_FILE_MODE: u32 = 0o600;

/// Verified peer credentials obtained from the kernel (`SO_PEERCRED` on Linux).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerCredentials {
    /// Peer process id (populated on Linux).
    pub pid: Option<i32>,
    /// Peer user id (populated on Linux).
    pub uid: Option<u32>,
    /// Peer group id (populated on Linux).
    pub gid: Option<u32>,
}

/// Failure binding or authenticating a local daemon socket connection.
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
    /// Connecting peer UID did not match the daemon's effective UID.
    #[error("rejected peer with uid {peer_uid} (expected {expected_uid})")]
    PeerUidMismatch {
        /// UID reported by `SO_PEERCRED`.
        peer_uid: u32,
        /// Effective UID of `ruvi-harnessd`.
        expected_uid: u32,
    },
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
        ensure_private_dir(parent)?;
        cleanup_stale_socket(&path)?;
        let listener = unix_socket::bind(&path)?;
        fs::set_permissions(&path, Permissions::from_mode(SOCKET_FILE_MODE))?;
        Ok(Self { path, listener })
    }

    /// Filesystem path of the bound socket.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Accepts one incoming client and verifies same-UID credentials before
    /// returning the stream.
    pub fn accept_verified(&self) -> Result<(UnixStream, PeerCredentials), SocketError> {
        let (stream, _addr) = self.listener.accept()?;
        let creds = verify_peer(&stream)?;
        Ok((stream, creds))
    }
}

impl Drop for DaemonSocket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Verifies that the peer connected to `stream` belongs to the same effective
/// UID as this daemon (`SO_PEERCRED` on Linux).
pub fn verify_peer(stream: &UnixStream) -> Result<PeerCredentials, SocketError> {
    #[cfg(target_os = "linux")]
    {
        let ucred = rustix::net::sockopt::socket_peercred(stream).map_err(io::Error::from)?;
        let expected_uid = rustix::process::geteuid().as_raw();
        let peer_uid = ucred.uid.as_raw();
        if peer_uid != expected_uid {
            return Err(SocketError::PeerUidMismatch {
                peer_uid,
                expected_uid,
            });
        }
        Ok(PeerCredentials {
            pid: Some(ucred.pid.as_raw_nonzero().get()),
            uid: Some(peer_uid),
            gid: Some(ucred.gid.as_raw()),
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = stream;
        // Directory mode 0700 + socket mode 0600 enforce same-user access on
        // non-Linux Unix systems (macOS).
        Ok(PeerCredentials {
            pid: None,
            uid: None,
            gid: None,
        })
    }
}

fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory for daemon socket dir",
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(SOCKET_DIR_MODE);
            builder.create(dir)?;
            let meta = fs::symlink_metadata(dir)?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory for daemon socket dir",
                ));
            }
        }
        Err(err) => return Err(err),
    }
    fs::set_permissions(dir, Permissions::from_mode(SOCKET_DIR_MODE))
}

fn cleanup_stale_socket(path: &Path) -> Result<(), SocketError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(SocketError::Io(err)),
    };
    if !meta.file_type().is_socket() {
        return Err(SocketError::NotASocket(path.to_path_buf()));
    }
    // If another live daemon responds on this socket, never unlink it.
    if unix_socket::connect(path).is_ok() {
        return Err(SocketError::AlreadyInUse(path.to_path_buf()));
    }
    fs::remove_file(path)?;
    Ok(())
}

#[cfg(test)]
#[path = "socket_tests.rs"]
mod tests;
