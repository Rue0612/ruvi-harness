//! Local `0700` Unix domain socket listener with Linux `SO_PEERCRED` same-UID
//! verification (Ruvi ADR 0015).
//!
//! By default `ruvi-harnessd` binds **zero** TCP ports and accepts only local
//! Unix connections owned by the same user.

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

    /// Accepts one client that only the private directory let in. For who
    /// can't use [`Self::accept_verified`]: in a sandbox the kernel shows a
    /// peer of another sandbox as process 0, which `rustix` can't take.
    pub fn accept_unverified(&self) -> io::Result<UnixStream> {
        self.listener.accept().map(|(stream, _)| stream)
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
        self.remove();
    }
}

fn file_at(path: &Path) -> io::Result<(u64, u64)> {
    let file = fs::symlink_metadata(path)?;
    Ok((file.dev(), file.ino()))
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

#[cfg(test)]
#[path = "socket_tests.rs"]
mod tests;
