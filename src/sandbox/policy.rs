//! The allow list of one agent, and the trampoline arguments that carry it.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{
    DEVICE_READ_PATHS, DEVICE_WRITE_PATHS, EXECUTE_FLAG, HOME_TOOLCHAIN_DIRS, LOADER_DIRS,
    NETWORK_FLAG, PROC_SELF, PROGRAM_SEPARATOR, READ_FLAG, RESOLV_CONF, SANDBOX_EXEC_ARG,
    SYSTEM_EXEC_DIRS, SYSTEM_READ_DIRS, WRITE_FLAG,
};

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
    /// The git directory shared by every worktree: read-only, so the agent
    /// can run `git status`, `git diff` and `git log` but never commit or
    /// move a branch.
    pub git_common_dir: &'a Path,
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
        policy.read.extend(paths(SYSTEM_READ_DIRS));
        policy.read.extend(paths(DEVICE_READ_PATHS));
        policy.read.push(PathBuf::from(PROC_SELF));
        policy.read.push(self.git_common_dir.to_path_buf());
        policy.write.extend(paths(DEVICE_WRITE_PATHS));
        policy.write.push(self.worktree.to_path_buf());
        policy.write.push(self.tmp_dir.to_path_buf());
        if self.network {
            policy.read.extend(resolver_target());
        }
        policy.execute.extend(paths(LOADER_DIRS));
        policy.execute.extend(paths(SYSTEM_EXEC_DIRS));
        policy.execute.push(self.worktree.to_path_buf());
        let search = self.path_var.map(std::env::split_paths);
        let dirs = search.into_iter().flatten().filter(|d| d.is_absolute());
        let toolchains = self
            .home
            .into_iter()
            .flat_map(|home| HOME_TOOLCHAIN_DIRS.iter().map(move |d| home.join(d)));
        for dir in dirs.chain(toolchains) {
            policy.read.push(dir.clone());
            policy.execute.push(dir);
        }
        dedup(&mut policy.read);
        dedup(&mut policy.write);
        dedup(&mut policy.execute);
        policy
    }

    /// A command that runs `program` with `args` in this sandbox, in the
    /// worktree, through the trampoline of `harness` (the plugin's own
    /// program). The temporary directory must exist.
    #[must_use]
    pub fn command(&self, harness: &Path, program: &OsStr, args: &[OsString]) -> Command {
        let mut command = Command::new(harness);
        command
            .arg(SANDBOX_EXEC_ARG)
            .args(self.policy().to_args())
            .arg(program)
            .args(args)
            .current_dir(self.worktree)
            .env("TMPDIR", self.tmp_dir)
            // The agent cannot read the home directory either.
            .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG);
        command
    }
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
            let list = match arg.to_str() {
                Some(PROGRAM_SEPARATOR) => {
                    let program = args.next().ok_or(ArgsError::NoProgram)?;
                    return Ok(SandboxedCommand {
                        policy,
                        program,
                        args: args.collect(),
                    });
                }
                Some(NETWORK_FLAG) => {
                    policy.network = true;
                    continue;
                }
                Some(READ_FLAG) => &mut policy.read,
                Some(WRITE_FLAG) => &mut policy.write,
                Some(EXECUTE_FLAG) => &mut policy.execute,
                _ => return Err(ArgsError::Unknown(arg.to_string_lossy().into_owned())),
            };
            let path = args
                .next()
                .ok_or_else(|| ArgsError::MissingPath(arg.to_string_lossy().into_owned()))?;
            list.push(PathBuf::from(path));
        }
        Err(ArgsError::NoProgram)
    }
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
