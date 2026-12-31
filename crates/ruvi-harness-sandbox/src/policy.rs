//! The allow list of one sandbox, and its resource caps.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{
    DEVICE_READ_PATHS, DEVICE_WRITE_PATHS, HOME_TOOLCHAIN_DIRS, LOADER_DIRS, PROC_SELF,
    SYSTEM_EXEC_DIRS, SYSTEM_READ_DIRS,
};

/// Default CPU time limit (in seconds) for Zone C console commands.
pub const DEFAULT_CONSOLE_CPU_SECS: u64 = 300;
/// Default maximum single file size (in bytes) for Zone C console commands.
pub const DEFAULT_CONSOLE_FSIZE_BYTES: u64 = 256 * 1024 * 1024;
/// Default maximum open file descriptors for Zone C console commands.
pub const DEFAULT_CONSOLE_NOFILE: u64 = 1024;

/// Kernel `rlimit` caps on a sandbox.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResourceLimits {
    /// `RLIMIT_CPU` cap in seconds (`None` keeps inherited limit).
    pub cpu_secs: Option<u64>,
    /// `RLIMIT_FSIZE` cap in bytes (`None` keeps inherited limit).
    pub fsize_bytes: Option<u64>,
    /// `RLIMIT_NOFILE` cap (`None` keeps inherited limit).
    pub nofile: Option<u64>,
    /// `RLIMIT_AS` address space cap in bytes (`None` keeps inherited limit).
    pub address_space_bytes: Option<u64>,
    /// How far it steps back when others want the processor too, up to 19
    /// (`None` for not at all).
    pub nice: Option<u8>,
}

impl ResourceLimits {
    /// Conservative default `rlimit` caps for offline Zone C commands.
    #[must_use]
    pub const fn console_defaults() -> Self {
        Self {
            cpu_secs: Some(DEFAULT_CONSOLE_CPU_SECS),
            fsize_bytes: Some(DEFAULT_CONSOLE_FSIZE_BYTES),
            nofile: Some(DEFAULT_CONSOLE_NOFILE),
            address_space_bytes: None,
            nice: None,
        }
    }
}

/// The allow list of one sandboxed process. Everything not listed is denied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxPolicy {
    /// Paths the program may read (files, and directories recursively).
    pub read: Vec<PathBuf>,
    /// Paths the program may read and change.
    pub write: Vec<PathBuf>,
    /// Paths whose programs may be run.
    pub execute: Vec<PathBuf>,
    /// Egress proxy socket relayed on a loopback port inside the sandbox (Zone
    /// A). The program may then connect to that one port and no other.
    pub proxy_socket: Option<PathBuf>,
    /// Socket the relay leaves for the daemon to reach the loopback ports
    /// of the sandbox (Zone A). The program may then use all of them.
    pub callback_socket: Option<PathBuf>,
    /// Optional `rlimit` resource caps.
    pub limits: ResourceLimits,
}

pub(crate) fn populate_base_paths(
    policy: &mut SandboxPolicy,
    worktree: &Path,
    git_dir: &Path,
    tmp_dir: &Path,
) {
    policy.read.extend(paths(SYSTEM_READ_DIRS));
    policy.read.extend(paths(DEVICE_READ_PATHS));
    policy.read.push(PathBuf::from(PROC_SELF));
    policy.read.push(git_dir.to_path_buf());
    policy.write.extend(paths(DEVICE_WRITE_PATHS));
    policy.write.push(worktree.to_path_buf());
    policy.write.push(tmp_dir.to_path_buf());
    policy.execute.extend(paths(LOADER_DIRS));
    policy.execute.extend(paths(SYSTEM_EXEC_DIRS));
}

pub(crate) fn append_search_and_toolchain_paths(
    policy: &mut SandboxPolicy,
    worktree: &Path,
    path_var: Option<&OsStr>,
    home: Option<&Path>,
) {
    policy.execute.push(worktree.to_path_buf());
    let search = path_var.map(std::env::split_paths);
    let dirs = search.into_iter().flatten().filter(|d| d.is_absolute());
    let toolchains = home
        .into_iter()
        .flat_map(|h| HOME_TOOLCHAIN_DIRS.iter().map(move |d| h.join(d)));
    for dir in dirs.chain(toolchains) {
        policy.read.push(dir.clone());
        policy.execute.push(dir);
    }
}

pub(crate) fn dedup_policy(policy: &mut SandboxPolicy) {
    dedup(&mut policy.read);
    dedup(&mut policy.write);
    dedup(&mut policy.execute);
}

fn paths(list: &[&str]) -> impl Iterator<Item = PathBuf> {
    list.iter().map(PathBuf::from)
}

/// Removes repeated paths, keeping the first of each.
fn dedup(list: &mut Vec<PathBuf>) {
    let mut seen = std::collections::BTreeSet::new();
    list.retain(|p| seen.insert(p.clone()));
}
