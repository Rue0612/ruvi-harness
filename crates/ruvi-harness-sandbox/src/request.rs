//! What a sandbox may see and do, as plain data: nothing here depends on who
//! makes the sandbox, so another process could.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

use crate::policy::ResourceLimits;

/// One sandbox. What isn't listed is denied.
///
/// Every sandbox also gets, without asking: its own namespaces with no way to
/// make others, its own `/dev` and `/proc`, Landlock, the system call filter,
/// and an end together with whoever asked for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxRequest {
    /// Program to run.
    pub program: OsString,
    /// Its arguments.
    pub args: Vec<OsString>,
    /// Its whole environment. The last value of a name counts.
    pub env: Vec<(OsString, OsString)>,
    /// Where it starts, a path of the sandbox.
    pub working_dir: PathBuf,
    /// Paths it may read (files, and directories recursively), where they are.
    /// One that doesn't exist is left out, here and in the next two lists.
    pub read: Vec<PathBuf>,
    /// Paths it may read and change.
    pub write: Vec<PathBuf>,
    /// Paths whose programs it may run.
    pub execute: Vec<PathBuf>,
    /// What stands at a path of the sandbox in place of what is there outside,
    /// by that path. Its source must exist. The lists above still decide
    /// whether the program may read or change it.
    pub mounts: BTreeMap<PathBuf, Mount>,
    /// What it reaches of the network.
    pub network: Network,
    /// Whether it may open terminals. They are its own: nothing outside sees
    /// them, and it sees none of outside.
    pub terminals: bool,
    /// Limits of the kernel on what it uses.
    pub limits: ResourceLimits,
}

/// What stands at a path of a sandbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    /// The path outside. `None` for an empty directory.
    pub source: Option<PathBuf>,
    /// Whether the sandbox can change it.
    pub writable: bool,
}

impl Mount {
    /// An empty directory, which hides what is there.
    #[must_use]
    pub const fn nothing() -> Self {
        Self {
            source: None,
            writable: false,
        }
    }

    /// `source`, which the sandbox can't change.
    #[must_use]
    pub fn read_only(source: impl Into<PathBuf>) -> Self {
        Self {
            source: Some(source.into()),
            writable: false,
        }
    }

    /// `source`, which the sandbox can change.
    #[must_use]
    pub fn writable(source: impl Into<PathBuf>) -> Self {
        Self {
            source: Some(source.into()),
            writable: true,
        }
    }
}

/// What a sandbox reaches of the network. None shares the computer's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Network {
    /// Nothing.
    #[default]
    None,
    /// Its own processes: over the sandbox's loopback, and through Unix sockets
    /// it creates in a directory.
    Own {
        /// The directory, a path of the sandbox that it may write to.
        sockets: PathBuf,
    },
    /// The proxy behind a socket, and no other address.
    Proxy {
        /// The proxy's socket, a path of the sandbox.
        socket: PathBuf,
        /// Where to leave the socket that reaches the program's own ports, for
        /// a sign-in. The program may then listen inside the sandbox.
        callback: Option<PathBuf>,
    },
}
