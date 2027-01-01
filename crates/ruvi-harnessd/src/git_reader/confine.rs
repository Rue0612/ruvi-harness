//! The confinement every reader git process runs in (`docs/cartography-design.md`
//! §2b): a sandbox with only the shim and the real objects directory readable, nothing
//! writable but `/dev/null`, no network namespace (so no TCP, UDP or DNS), no
//! home directory, a clean environment and git's own safety switches.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::{
    DEFAULT_CONSOLE_NOFILE, DEVICE_READ_PATHS, DEVICE_WRITE_PATHS, LOADER_DIRS, NO_GLOBAL_CONFIG,
    Network, ResourceLimits, SYSTEM_READ_DIRS, Sandbox, SandboxRequest, Sandboxes, find_executable,
};

/// The git program name, looked up in `$PATH` by [`find_git`].
pub const GIT_PROGRAM_NAME: &str = "git";
/// CPU seconds one reader process may use before the kernel stops it. A
/// long-lived batch process that reaches it is respawned on the next read.
pub const READER_CPU_SECS: u64 = 600;
/// Git switches before every subcommand, after `--git-dir`: replace refs are
/// never applied, no optional lock is taken, and no repository program can be
/// configured (the shim's config is the harness's own; these hold even if
/// that ever changes).
const SAFETY_ARGS: &[&str] = &[
    "--no-replace-objects",
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.attributesFile=/dev/null",
];
/// The only baseline environment of a confined git process (after `env_clear`).
const CONFINED_GIT_ENV: &[(&str, &str)] = &[
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("LC_ALL", "C"),
];
/// Prefix of the option that names the git directory.
const GIT_DIR_OPTION: &str = "--git-dir=";

/// Caller-specific parameters for [`confined_git_request`].
pub(crate) struct ConfinedGitRequest<'a> {
    /// Absolute path of `git`.
    pub(crate) git: &'a Path,
    /// Working directory inside the sandbox.
    pub(crate) working_dir: &'a Path,
    /// Arguments placed before the shared Git safety switches (for example `--git-dir=<shim>`).
    pub(crate) leading_args: &'a [OsString],
    /// Arguments placed after the shared Git safety switches.
    pub(crate) trailing_args: &'a [&'a str],
    /// Caller-specific read paths appended after system and device read paths.
    pub(crate) extra_read: Vec<PathBuf>,
    /// Caller-specific environment pairs appended after the baseline environment.
    pub(crate) extra_env: &'a [(&'a str, &'a str)],
    /// CPU-second limit for the confined Git process.
    pub(crate) cpu_secs: u64,
}

/// Builds a baseline confined `git` [`SandboxRequest`] with shared safety
/// switches, environment, filesystem rules, no network, and resource limits.
#[must_use]
pub(crate) fn confined_git_request(spec: ConfinedGitRequest<'_>) -> SandboxRequest {
    let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
    let mut read = paths(SYSTEM_READ_DIRS);
    read.extend(paths(DEVICE_READ_PATHS));
    read.extend(spec.extra_read);
    let mut execute = paths(LOADER_DIRS);
    execute.push(spec.git.to_path_buf());
    let mut args = spec.leading_args.to_vec();
    args.extend(
        SAFETY_ARGS
            .iter()
            .chain(spec.trailing_args)
            .map(OsString::from),
    );
    let mut env = env_of(CONFINED_GIT_ENV);
    env.extend(env_of(spec.extra_env));
    SandboxRequest {
        program: spec.git.as_os_str().to_os_string(),
        args,
        env,
        working_dir: spec.working_dir.to_path_buf(),
        read,
        write: paths(DEVICE_WRITE_PATHS),
        execute,
        mounts: BTreeMap::new(),
        network: Network::None,
        terminals: false,
        limits: ResourceLimits {
            cpu_secs: Some(spec.cpu_secs),
            nofile: Some(DEFAULT_CONSOLE_NOFILE),
            ..ResourceLimits::default()
        },
    }
}

/// Where and how reader processes run.
#[derive(Clone, Debug)]
pub struct ReaderSandbox {
    /// Makes the sandbox.
    pub sandboxes: Sandboxes,
    /// Absolute path of git.
    pub git: PathBuf,
    /// The shim repository.
    pub shim: PathBuf,
    /// The real objects directories the shim borrows from.
    pub objects: Vec<PathBuf>,
}

impl ReaderSandbox {
    /// A confined `git <safety switches> <args>` against the shim.
    #[must_use]
    pub fn command(&self, args: &[&str]) -> Sandbox {
        self.sandboxes.sandbox(self.request(args))
    }

    /// What that process may see and do.
    fn request(&self, args: &[&str]) -> SandboxRequest {
        let mut git_dir = OsString::from(GIT_DIR_OPTION);
        git_dir.push(&self.shim);
        let mut extra_read = Vec::with_capacity(1 + self.objects.len());
        extra_read.push(self.shim.clone());
        extra_read.extend(self.objects.iter().cloned());
        confined_git_request(ConfinedGitRequest {
            git: &self.git,
            working_dir: &self.shim,
            leading_args: &[git_dir],
            trailing_args: args,
            extra_read,
            extra_env: &[],
            cpu_secs: READER_CPU_SECS,
        })
    }
}

/// `vars` as the environment of a sandbox.
fn env_of(vars: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let owned = |(name, value): &(&str, &str)| (name.into(), value.into());
    vars.iter().map(owned).collect()
}

/// Git, in the absolute directories of `path_var`.
#[must_use]
pub fn find_git(path_var: Option<&OsStr>) -> Option<PathBuf> {
    find_executable(GIT_PROGRAM_NAME, path_var)
}

/// Whether `path` is a regular file with an execute bit (any regular file
/// off Unix).
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        const ANY_EXECUTE_BITS: u32 = 0o111;
        meta.is_file() && meta.permissions().mode() & ANY_EXECUTE_BITS != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}
