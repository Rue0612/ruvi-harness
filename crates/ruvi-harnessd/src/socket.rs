//! Local `0700` Unix domain socket listener with cross-platform same-UID
//! peer verification (Ruvi ADR 0015).
//!
//! By default `ruvi-harnessd` binds **zero** TCP ports and accepts only local
//! Unix connections owned by the same user.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use ruvi_plugin_sdk::unix_socket::{self, PeerVerifier, StaleSocketError};

/// Default socket filename inside the daemon's private directory.
pub const DEFAULT_SOCKET_NAME: &str = "daemon.sock";
/// Owner-only directory permissions enforced on the socket parent directory.
pub const SOCKET_DIR_MODE: u32 = unix_socket::PRIVATE_DIR_MODE;
/// Owner-only permissions enforced on the bound Unix socket file.
pub const SOCKET_FILE_MODE: u32 = unix_socket::SOCKET_MODE;

/// Verified peer credentials obtained from the kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerCredentials {
    /// Peer process id, when exposed by the kernel or sandbox.
    pub pid: Option<i32>,
    /// Peer user id.
    pub uid: Option<u32>,
    /// Peer group id.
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
        /// UID reported by the kernel.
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
    verifier: PeerVerifier,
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
        unix_socket::ensure_private_dir(parent)?;
        unix_socket::cleanup_stale_socket(&path).map_err(|err| match err {
            StaleSocketError::NotASocket => SocketError::NotASocket(path.clone()),
            StaleSocketError::AlreadyInUse => SocketError::AlreadyInUse(path.clone()),
            StaleSocketError::Io(io_err) => SocketError::Io(io_err),
        })?;
        let listener = unix_socket::bind(&path)?;
        let owner = match unix_socket::harden_socket(&path) {
            Ok(owner) => owner,
            Err(err) => {
                let _ = fs::remove_file(&path);
                return Err(SocketError::Io(err));
            }
        };
        let verifier = match PeerVerifier::new(owner) {
            Ok(verifier) => verifier,
            Err(err) => {
                let _ = fs::remove_file(&path);
                return Err(SocketError::Io(err));
            }
        };
        Ok(Self {
            path,
            listener,
            verifier,
        })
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
        let (stream, creds) = self.verifier.verify(stream)?;
        Ok((
            stream,
            PeerCredentials {
                pid: creds.pid,
                uid: Some(creds.uid),
                gid: Some(creds.gid),
            },
        ))
    }
}

impl Drop for DaemonSocket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Verifies that the peer connected to `stream` belongs to the same effective
/// UID as the socket owner.
pub fn verify_peer(stream: &UnixStream) -> Result<PeerCredentials, SocketError> {
    let expected_uid = expected_peer_uid(stream)?;
    let verifier = PeerVerifier::new(expected_uid)?;
    let cloned = stream.try_clone()?;
    let (_stream, creds) = verifier.verify(cloned)?;
    Ok(PeerCredentials {
        pid: creds.pid,
        uid: Some(creds.uid),
        gid: Some(creds.gid),
    })
}

fn expected_peer_uid(stream: &UnixStream) -> io::Result<u32> {
    if let Some(path) = stream.local_addr()?.as_pathname() {
        return Ok(fs::symlink_metadata(path)?.uid());
    }
    #[cfg(target_os = "linux")]
    {
        Ok(rustix::process::geteuid().as_raw())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "cannot determine expected owner UID for unnamed Unix socket",
        ))
    }
}

#[cfg(test)]
#[path = "socket_tests.rs"]
mod tests;
