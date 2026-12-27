//! The allow list of one agent, resource caps, and the trampoline arguments
//! that carry them.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{
    CALLBACK_SOCKET_FLAG, DEVICE_READ_PATHS, DEVICE_WRITE_PATHS, EXECUTE_FLAG, HOME_TOOLCHAIN_DIRS,
    LOADER_DIRS, NETWORK_FLAG, NO_GLOBAL_CONFIG, PROC_SELF, PROGRAM_SEPARATOR, PROXY_SOCKET_FLAG,
    READ_FLAG, RESOLV_CONF, RLIMIT_AS_FLAG, RLIMIT_CPU_FLAG, RLIMIT_FSIZE_FLAG, RLIMIT_NOFILE_FLAG,
    SANDBOX_EXEC_ARG, SYSTEM_EXEC_DIRS, SYSTEM_READ_DIRS, WRITE_FLAG,
};

/// Default CPU time limit (in seconds) for Zone C console commands.
pub const DEFAULT_CONSOLE_CPU_SECS: u64 = 300;
/// Default maximum single file size (in bytes) for Zone C console commands.
pub const DEFAULT_CONSOLE_FSIZE_BYTES: u64 = 256 * 1024 * 1024;
/// Default maximum open file descriptors for Zone C console commands.
pub const DEFAULT_CONSOLE_NOFILE: u64 = 1024;

/// Kernel `rlimit` caps applied by the trampoline before `exec`.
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
    /// TCP connections and listening are allowed.
    pub network: bool,
    /// Egress proxy socket relayed on a loopback port inside the sandbox (Zone
    /// A). The program may then connect to that one port and no other.
    pub proxy_socket: Option<PathBuf>,
    /// Socket the trampoline leaves for the daemon to reach the loopback ports
    /// of the sandbox (Zone A). The program may then use all of them.
    pub callback_socket: Option<PathBuf>,
    /// Optional `rlimit` resource caps enforced before `exec`.
    pub limits: ResourceLimits,
}

/// What the trampoline was asked to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxedCommand {
    /// The rules to apply.
    pub policy: SandboxPolicy,
    /// Program to run once the rules apply.
    pub program: OsString,
    /// Its arguments.
    pub args: Vec<OsString>,
}

/// Why the trampoline arguments could not be read.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ArgsError {
    /// An option that takes a path was last.
    #[error("`{0}` needs a path")]
    MissingPath(String),
    /// An option that takes a numeric limit was last.
    #[error("`{0}` needs a numeric limit")]
    MissingValue(String),
    /// A numeric limit argument could not be parsed as an integer.
    #[error("`{flag}` needs an unsigned integer, got `{value}`")]
    InvalidNumber {
        /// Option flag name.
        flag: String,
        /// Invalid raw argument.
        value: String,
    },
    /// An option the trampoline does not know.
    #[error("unknown option `{0}`")]
    Unknown(String),
    /// Nothing after `--`.
    #[error("no program to run after `--`")]
    NoProgram,
}

/// Everything an agent's policy is built from.
#[derive(Clone, Copy, Debug)]
pub struct AgentSandbox<'a> {
    /// The agent's worktree: readable, writable and runnable (build scripts
    /// and test binaries live there).
    pub worktree: &'a Path,
    /// The worktree's own git directory: read-only, so the agent can run
    /// `git status`, `git diff` and `git log` but never commit or move a
    /// branch.
    pub git_dir: &'a Path,
    /// The agent's private temporary directory (`TMPDIR`).
    pub tmp_dir: &'a Path,
    /// `$PATH`: its directories are readable and runnable.
    pub path_var: Option<&'a OsStr>,
    /// `$HOME`, for the toolchain directories.
    pub home: Option<&'a Path>,
    /// Whether the agent may reach the network (agents reach their model's
    /// API through it).
    pub network: bool,
}

impl AgentSandbox<'_> {
    /// The agent's allow list.
    #[must_use]
    pub fn policy(&self) -> SandboxPolicy {
        let mut policy = SandboxPolicy {
            network: self.network,
            ..SandboxPolicy::default()
        };
        populate_base_paths(&mut policy, self.worktree, self.git_dir, self.tmp_dir);
        if self.network {
            policy.read.extend(resolver_target());
        }
        append_search_and_toolchain_paths(&mut policy, self.worktree, self.path_var, self.home);
        dedup_policy(&mut policy);
        policy
    }

    /// A command that runs `program` with `args` in this sandbox, in the
    /// worktree, through the trampoline of `harness`. The temporary directory
    /// must exist.
    #[must_use]
    pub fn command(&self, harness: &Path, program: &OsStr, args: &[OsString]) -> Command {
        #[expect(
            clippy::disallowed_methods,
            reason = "the trampoline, which confines the program"
        )]
        let mut command = Command::new(harness);
        command
            .arg(SANDBOX_EXEC_ARG)
            .args(self.policy().to_args())
            .arg(program)
            .args(args)
            .current_dir(self.worktree)
            .env("TMPDIR", self.tmp_dir)
            // The worktree's `.git` names the directory every worktree shares.
            .env("GIT_DIR", self.git_dir)
            .env("GIT_WORK_TREE", self.worktree)
            // The agent cannot read the home directory either.
            .env("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG);
        command
    }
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

impl SandboxPolicy {
    /// The trampoline options for this policy, ending with `--` (the caller
    /// appends the program and its arguments).
    #[must_use]
    pub fn to_args(&self) -> Vec<OsString> {
        let mut args = Vec::new();
        for (flag, paths) in [
            (READ_FLAG, &self.read),
            (WRITE_FLAG, &self.write),
            (EXECUTE_FLAG, &self.execute),
        ] {
            for path in paths {
                args.push(OsString::from(flag));
                args.push(path.as_os_str().to_owned());
            }
        }
        if self.network {
            args.push(OsString::from(NETWORK_FLAG));
        }
        if let Some(socket) = &self.proxy_socket {
            args.push(OsString::from(PROXY_SOCKET_FLAG));
            args.push(socket.as_os_str().to_owned());
        }
        if let Some(socket) = &self.callback_socket {
            args.push(OsString::from(CALLBACK_SOCKET_FLAG));
            args.push(socket.as_os_str().to_owned());
        }
        for (flag, value) in [
            (RLIMIT_CPU_FLAG, self.limits.cpu_secs),
            (RLIMIT_FSIZE_FLAG, self.limits.fsize_bytes),
            (RLIMIT_NOFILE_FLAG, self.limits.nofile),
            (RLIMIT_AS_FLAG, self.limits.address_space_bytes),
        ] {
            if let Some(val) = value {
                args.push(OsString::from(flag));
                args.push(OsString::from(val.to_string()));
            }
        }
        args.push(OsString::from(PROGRAM_SEPARATOR));
        args
    }

    /// Reads the trampoline arguments (everything after
    /// [`SANDBOX_EXEC_ARG`]).
    pub fn parse_args(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<SandboxedCommand, ArgsError> {
        let mut policy = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some(PROGRAM_SEPARATOR) => {
                    let program = args.next().ok_or(ArgsError::NoProgram)?;
                    return Ok(SandboxedCommand {
                        policy,
                        program,
                        args: args.collect(),
                    });
                }
                Some(NETWORK_FLAG) => policy.network = true,
                Some(PROXY_SOCKET_FLAG) => {
                    policy.proxy_socket = Some(next_path(&mut args, PROXY_SOCKET_FLAG)?);
                }
                Some(CALLBACK_SOCKET_FLAG) => {
                    policy.callback_socket = Some(next_path(&mut args, CALLBACK_SOCKET_FLAG)?);
                }
                Some(READ_FLAG) => policy.read.push(next_path(&mut args, READ_FLAG)?),
                Some(WRITE_FLAG) => policy.write.push(next_path(&mut args, WRITE_FLAG)?),
                Some(EXECUTE_FLAG) => policy.execute.push(next_path(&mut args, EXECUTE_FLAG)?),
                Some(RLIMIT_CPU_FLAG) => {
                    policy.limits.cpu_secs = Some(next_u64(&mut args, RLIMIT_CPU_FLAG)?);
                }
                Some(RLIMIT_FSIZE_FLAG) => {
                    policy.limits.fsize_bytes = Some(next_u64(&mut args, RLIMIT_FSIZE_FLAG)?);
                }
                Some(RLIMIT_NOFILE_FLAG) => {
                    policy.limits.nofile = Some(next_u64(&mut args, RLIMIT_NOFILE_FLAG)?);
                }
                Some(RLIMIT_AS_FLAG) => {
                    policy.limits.address_space_bytes = Some(next_u64(&mut args, RLIMIT_AS_FLAG)?);
                }
                _ => return Err(ArgsError::Unknown(arg.to_string_lossy().into_owned())),
            }
        }
        Err(ArgsError::NoProgram)
    }
}

fn next_path(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<PathBuf, ArgsError> {
    args.next()
        .map(PathBuf::from)
        .ok_or_else(|| ArgsError::MissingPath(flag.to_owned()))
}

fn next_u64(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<u64, ArgsError> {
    let raw = args
        .next()
        .ok_or_else(|| ArgsError::MissingValue(flag.to_owned()))?;
    let text = raw.to_string_lossy();
    text.parse::<u64>().map_err(|_| ArgsError::InvalidNumber {
        flag: flag.to_owned(),
        value: text.into_owned(),
    })
}

fn paths(list: &[&str]) -> impl Iterator<Item = PathBuf> {
    list.iter().map(PathBuf::from)
}

/// Where [`RESOLV_CONF`] really is, when it is a link elsewhere.
fn resolver_target() -> Option<PathBuf> {
    let target = std::fs::canonicalize(RESOLV_CONF).ok()?;
    (target != Path::new(RESOLV_CONF)).then_some(target)
}

/// Removes repeated paths, keeping the first of each.
fn dedup(list: &mut Vec<PathBuf>) {
    let mut seen = std::collections::BTreeSet::new();
    list.retain(|p| seen.insert(p.clone()));
}
