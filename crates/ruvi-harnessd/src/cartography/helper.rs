//! How `ruvi-harness-indexer` runs: as a `bwrap --unshare-all` helper around
//! the daemon's own `sandbox-exec` trampoline (no network namespace, so no
//! TCP, UDP or DNS), with nothing readable but the loader directories and the
//! helper itself, nothing writable, no network, a clean environment and a
//! CPU limit (`docs/cartography-design.md` §1). The helper reads blob bytes
//! on stdin and writes answers on stdout, so it needs no file at all.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use collective::cartography::wire::{CONTRACTS_FLAG, STUBS_FLAG};
use ruvi_harness_sandbox::{
    Bubblewrap, HelperSpec, LOADER_DIRS, ResourceLimits, SandboxPolicy, helper_bwrap_args,
};

use crate::git_reader::is_executable_file;

/// File name of the helper, looked up next to the daemon's executable.
pub const INDEXER_PROGRAM_NAME: &str = "ruvi-harness-indexer";
/// CPU seconds one helper process may use. A cold index of 100 kLOC is
/// budgeted at 1 s wall time (design §6); a process that loops on hostile
/// input is stopped by the kernel even if the per-blob deadline missed it.
pub const INDEXER_CPU_SECS: u64 = 120;
/// Open files one helper process may hold: its three standard streams and a
/// few the runtime may open.
pub const INDEXER_NOFILE: u64 = 16;
/// Working directory of the helper (it reads no file, so any fixed
/// directory does; this one exists everywhere).
const INDEXER_WORKING_DIR: &str = "/";

/// Where and how the helper runs.
#[derive(Clone, Debug)]
pub struct IndexerSandbox {
    /// The host's `bwrap`.
    pub bubblewrap: Bubblewrap,
    /// Program that understands `sandbox-exec` (the daemon's own executable).
    pub trampoline: PathBuf,
    /// Absolute path of `ruvi-harness-indexer`.
    pub helper: PathBuf,
}

impl IndexerSandbox {
    /// The allow list of a helper process.
    #[must_use]
    pub fn policy(&self) -> SandboxPolicy {
        let mut runnable: Vec<PathBuf> = LOADER_DIRS.iter().map(PathBuf::from).collect();
        runnable.push(self.helper.clone());
        SandboxPolicy {
            read: runnable.clone(),
            write: Vec::new(),
            execute: runnable,
            network: false,
            proxy_socket: None,
            callback_socket: None,
            limits: ResourceLimits {
                cpu_secs: Some(INDEXER_CPU_SECS),
                nofile: Some(INDEXER_NOFILE),
                ..ResourceLimits::default()
            },
        }
    }

    /// A confined helper process, ready for its pipes.
    #[must_use]
    pub fn command(&self) -> Command {
        self.command_with(&[])
    }

    /// A confined helper process that suggests broken bodies.
    #[must_use]
    pub fn stubs_command(&self) -> Command {
        self.command_with(&[OsString::from(STUBS_FLAG)])
    }

    /// A confined helper process that checks contracts.
    #[must_use]
    pub fn contracts_command(&self) -> Command {
        self.command_with(&[OsString::from(CONTRACTS_FLAG)])
    }

    fn command_with(&self, args: &[OsString]) -> Command {
        let policy = self.policy();
        let spec = HelperSpec {
            policy: &policy,
            working_dir: Path::new(INDEXER_WORKING_DIR),
            env: &[],
        };
        let mut command = self.bubblewrap.command();
        command
            .args(helper_bwrap_args(
                &self.trampoline,
                &spec,
                self.helper.as_os_str(),
                args,
            ))
            .current_dir(INDEXER_WORKING_DIR)
            .env_clear();
        command
    }
}

/// The helper installed next to `daemon_exe`, if it is an executable file.
/// Releases ship both executables in one directory, as `cargo build` does.
#[must_use]
pub fn find_indexer(daemon_exe: &Path) -> Option<PathBuf> {
    let helper = daemon_exe.parent()?.join(INDEXER_PROGRAM_NAME);
    is_executable_file(&helper).then_some(helper)
}
