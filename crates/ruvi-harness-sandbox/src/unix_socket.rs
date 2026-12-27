//! Unix sockets at paths of any length (decision `0025`), delegated to
//! `ruvi_plugin_sdk::unix_socket`.

#![cfg(unix)]

pub use ruvi_plugin_sdk::unix_socket::{
    PeerCredentials, PeerVerifier, SOCKET_MODE, StaleSocketError, bind, check_path,
    cleanup_stale_socket, connect, harden_socket,
};

#[cfg(test)]
#[path = "unix_socket_tests.rs"]
mod tests;
