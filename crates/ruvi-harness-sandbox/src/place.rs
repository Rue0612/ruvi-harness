//! The one place that makes sandboxes. Everything the daemon confines is asked
//! for here, as a [`SandboxRequest`]; nobody else knows how one is made.

use std::io;
use std::path::{Path, PathBuf};

use crate::SandboxError;
use crate::bubblewrap::Bubblewrap;
use crate::request::SandboxRequest;
use crate::running::{Launch, Pipes, Running};

const PATH_ENV: &str = "PATH";

/// Makes sandboxes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sandboxes {
    /// The harness's program, which confines itself in a sandbox before it
    /// becomes the program asked for. Agents also run it, for their tools.
    pub(crate) own_program: PathBuf,
    pub(crate) bubblewrap: Option<Bubblewrap>,
}

impl Sandboxes {
    /// Looks for what makes them in the `$PATH` of this process, and nowhere
    /// else: an agent's own `$PATH` also has directories that Ruvi fills with
    /// downloaded programs. `own_program` is the harness's program.
    #[must_use]
    pub fn new(own_program: PathBuf) -> Self {
        let path_var = std::env::var_os(PATH_ENV);
        Self {
            own_program,
            bubblewrap: Bubblewrap::find(path_var.as_deref()),
        }
    }

    /// Whether this computer has what makes a sandbox. Without it, nothing
    /// starts.
    #[must_use]
    pub const fn available(&self) -> bool {
        self.bubblewrap.is_some()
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
        let Some(bubblewrap) = &self.bubblewrap else {
            return Err(io::Error::other(SandboxError::BubblewrapMissing));
        };
        let mut command = bubblewrap.command();
        command.args(crate::bwrap_args::bwrap_args(&self.own_program, request));
        command.launch(pipes)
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
            bubblewrap: None,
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
