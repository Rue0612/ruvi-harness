//! The one place that makes sandboxes. Everything the daemon confines is asked
//! for here, as a [`SandboxRequest`]; nobody else knows how one is made.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use crate::SandboxError;
use crate::bubblewrap::Bubblewrap;
use crate::request::SandboxRequest;
use crate::running::{Launch, Pipes, Running};

/// Makes sandboxes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sandboxes {
    /// The harness's program, which confines itself in a sandbox before it
    /// becomes the program asked for. Agents also run it, for their tools.
    pub(crate) own_program: PathBuf,
    pub(crate) bubblewrap: Option<Bubblewrap>,
}

impl Sandboxes {
    /// Looks in `path_var` for what makes them. `own_program` is the harness's
    /// program.
    #[must_use]
    pub fn new(own_program: PathBuf, path_var: Option<&OsStr>) -> Self {
        Self {
            own_program,
            bubblewrap: Bubblewrap::find(path_var),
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
        if request.clean_start {
            command.env_clear().current_dir("/");
        }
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
