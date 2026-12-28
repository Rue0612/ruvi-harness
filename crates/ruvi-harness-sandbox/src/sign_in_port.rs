//! The port that Ruvi opens for the browser's answer to a sign-in. Like the
//! sandboxes, only Linux has it.

use std::io;
use std::path::Path;
use std::time::Instant;

use ruvi_plugin_sdk::services::SignInListen;

/// An open port, held by Ruvi. Dropping it closes the port.
#[derive(Debug)]
pub struct SignInPort {
    #[cfg(target_os = "linux")]
    port: ruvi_plugin_sdk::services::SignInPort,
    #[cfg(not(target_os = "linux"))]
    port: std::convert::Infallible,
}

#[cfg(target_os = "linux")]
impl SignInPort {
    /// Asks Ruvi's service at the socket `ruvi` to open the port of `request`.
    ///
    /// # Errors
    /// Ruvi doesn't open it.
    pub fn open(ruvi: &Path, request: SignInListen) -> Result<Self, String> {
        ruvi_plugin_sdk::services::SignInPort::open(ruvi, request)
            .map(|port| Self { port })
            .map_err(|err| err.to_string())
    }

    /// Waits until `until` for the path and query that the browser asks for.
    /// It is a secret: never log it.
    ///
    /// # Errors
    /// [`io::ErrorKind::TimedOut`] when nothing came, another when the port
    /// closed.
    pub fn next(&mut self, until: Instant) -> io::Result<String> {
        self.port
            .next(ruvi_plugin_sdk::services::Wait::Until(until))
    }
}

#[cfg(not(target_os = "linux"))]
impl SignInPort {
    /// Nothing to ask here.
    ///
    /// # Errors
    /// Always.
    pub fn open(_ruvi: &Path, _request: SignInListen) -> Result<Self, String> {
        Err("Ruvi opens it only on Linux".to_owned())
    }

    /// Never called: there is no such port.
    ///
    /// # Errors
    /// None.
    pub fn next(&mut self, _until: Instant) -> io::Result<String> {
        match self.port {}
    }
}
