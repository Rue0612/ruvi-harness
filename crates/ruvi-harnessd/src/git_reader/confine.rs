//! The confinement every reader git process runs in (`docs/cartography-design.md`
//! §2b): a sandbox with only the shim and the real objects directory readable, nothing
//! writable but `/dev/null`, no network namespace (so no TCP, UDP or DNS), no
//! home directory, a clean environment and git's own safety switches.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::{
    DEFAULT_CONSOLE_NOFILE, DEVICE_READ_PATHS, DEVICE_WRITE_PATHS, LOADER_DIRS, NO_GLOBAL_CONFIG,
    Network, ResourceLimits, SYSTEM_READ_DIRS, Sandbox, SandboxRequest, Sandboxes,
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
/// The only environment of a reader process (after `env_clear`).
const READER_ENV: &[(&str, &str)] = &[
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("LC_ALL", "C"),
];
/// Prefix of the option that names the git directory.
const GIT_DIR_OPTION: &str = "--git-dir=";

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
        let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut read = paths(SYSTEM_READ_DIRS);
        read.extend(paths(DEVICE_READ_PATHS));
        read.push(self.shim.clone());
        read.extend(self.objects.iter().cloned());
        let mut execute = paths(LOADER_DIRS);
        execute.push(self.git.clone());
        let mut git_dir = OsString::from(GIT_DIR_OPTION);
        git_dir.push(&self.shim);
        let mut git_args = vec![git_dir];
        git_args.extend(SAFETY_ARGS.iter().chain(args).map(OsString::from));
        SandboxRequest {
            program: self.git.clone().into_os_string(),
            args: git_args,
            env: env_of(READER_ENV),
            working_dir: self.shim.clone(),
            read,
            write: paths(DEVICE_WRITE_PATHS),
            execute,
            mounts: BTreeMap::new(),
            network: Network::None,
            limits: ResourceLimits {
                cpu_secs: Some(READER_CPU_SECS),
                nofile: Some(DEFAULT_CONSOLE_NOFILE),
                ..ResourceLimits::default()
            },
            clean_start: true,
        }
    }
}

/// `vars` as the environment of a sandbox.
pub(crate) fn env_of(vars: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let owned = |(name, value): &(&str, &str)| (name.into(), value.into());
    vars.iter().map(owned).collect()
}

/// The first executable file named [`GIT_PROGRAM_NAME`] in the absolute
/// directories of `path_var` (relative entries are ignored: they would
/// depend on the daemon's working directory).
#[must_use]
pub fn find_git(path_var: Option<&OsStr>) -> Option<PathBuf> {
    let dirs = path_var.map(std::env::split_paths)?;
    dirs.filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(GIT_PROGRAM_NAME))
        .find(|candidate| is_executable_file(candidate))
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
