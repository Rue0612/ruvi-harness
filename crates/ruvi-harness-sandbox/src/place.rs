//! The one place that gets sandboxes. Everything the daemon confines is asked
//! for here, as a [`SandboxRequest`], and Ruvi's service makes it.

use std::io;
use std::path::{Path, PathBuf};

use ruvi_plugin_sdk::services::SERVICES_ENV;

use crate::SandboxError;
use crate::request::SandboxRequest;
use crate::running::{Launch, Pipes, Running};

/// Asks Ruvi's service for sandboxes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sandboxes {
    /// The harness's program, which stands between an agent and its proxy.
    /// Agents also run it, for their tools.
    pub(crate) own_program: PathBuf,
    /// The socket of Ruvi's service.
    pub(crate) service: Option<PathBuf>,
}

impl Sandboxes {
    /// `own_program` is the harness's program. Ruvi names its service to the
    /// services it starts, in [`SERVICES_ENV`].
    #[must_use]
    pub fn new(own_program: PathBuf) -> Self {
        Self {
            own_program,
            service: std::env::var_os(SERVICES_ENV).map(PathBuf::from),
        }
    }

    /// Whether there is someone to ask. Without it, nothing starts.
    #[must_use]
    pub const fn available(&self) -> bool {
        self.service.is_some()
    }

    /// The harness's program.
    #[must_use]
    pub fn own_program(&self) -> &Path {
        &self.own_program
    }

    /// The sandbox of `request`, to start later.
    #[must_use]
    pub fn sandbox(&self, request: SandboxRequest) -> Sandbox {
        Sandbox {
            place: self.clone(),
            request,
        }
    }

    /// Starts the sandbox of `request`, from any thread.
    ///
    /// # Errors
    /// The sandbox can't be made. Nothing runs without one.
    #[cfg(target_os = "linux")]
    pub fn start(&self, request: &SandboxRequest, pipes: Pipes) -> io::Result<Running> {
        let Some(service) = &self.service else {
            return Err(io::Error::other(SandboxError::NoService));
        };
        let request = crate::ask::wire(&self.own_program, request)?;
        Running::ask(service, request, pipes)
    }

    /// Fail-closed on non-Linux hosts until platform parity exists (ADR 0006).
    #[cfg(not(target_os = "linux"))]
    pub fn start(&self, _request: &SandboxRequest, _pipes: Pipes) -> io::Result<Running> {
        Err(io::Error::other(SandboxError::UnsupportedPlatform))
    }
}

/// A sandbox that can be started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sandbox {
    place: Sandboxes,
    request: SandboxRequest,
}

impl Sandbox {
    /// What it may see and do.
    #[must_use]
    pub const fn request(&self) -> &SandboxRequest {
        &self.request
    }
}

impl Launch for Sandbox {
    fn launch(&mut self, pipes: Pipes) -> io::Result<Running> {
        self.place.start(&self.request, pipes)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::policy::ResourceLimits;
    use crate::request::Network;
    use crate::running::Output;

    /// Without what makes a sandbox the program must not run at all.
    #[test]
    fn nothing_starts_without_a_sandbox() {
        let tmp = tempfile::tempdir().unwrap();
        let ran = tmp.path().join("ran");
        let place = Sandboxes {
            own_program: PathBuf::from("/bin/sh"),
            service: None,
        };
        assert!(!place.available());
        let request = SandboxRequest {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!(": > '{}'", ran.display()).into()],
            env: Vec::new(),
            working_dir: tmp.path().to_path_buf(),
            read: vec![PathBuf::from("/")],
            write: vec![tmp.path().to_path_buf()],
            execute: vec![PathBuf::from("/")],
            mounts: BTreeMap::new(),
            network: Network::None,
            terminals: false,
            limits: ResourceLimits::default(),
        };
        let pipes = Pipes {
            stdin: false,
            stdout: Output::Discard,
            stderr: Output::Discard,
        };
        let started = place.sandbox(request).launch(pipes);
        if let Ok(mut running) = started {
            running.wait().unwrap();
            panic!("it started, and ran: {}", ran.exists());
        }
        assert!(!ran.exists());
    }
}
