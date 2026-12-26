//! The confinement every reader git process runs in (`docs/cartography-design.md`
//! §2b): a `bwrap --unshare-all` helper around the `sandbox-exec` trampoline,
//! with only the shim and the real objects directory readable, nothing
//! writable but `/dev/null`, no network namespace (so no TCP, UDP or DNS), no
//! home directory, a clean environment and git's own safety switches.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harness_sandbox::{
    Bubblewrap, DEFAULT_CONSOLE_NOFILE, DEVICE_READ_PATHS, DEVICE_WRITE_PATHS, HelperSpec,
    LOADER_DIRS, NO_GLOBAL_CONFIG, ResourceLimits, SYSTEM_READ_DIRS, SandboxPolicy,
    helper_bwrap_args,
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
/// Working directory of the `bwrap` process itself (its child gets the shim).
pub(crate) const LAUNCHER_WORKING_DIR: &str = "/";

/// Where and how reader processes run.
#[derive(Clone, Debug)]
pub struct ReaderSandbox {
    /// The host's `bwrap`.
    pub bubblewrap: Bubblewrap,
    /// Program that understands `sandbox-exec` (the daemon's own executable).
    pub trampoline: PathBuf,
    /// Absolute path of git.
    pub git: PathBuf,
    /// The shim repository.
    pub shim: PathBuf,
    /// The real objects directories the shim borrows from.
    pub objects: Vec<PathBuf>,
}

impl ReaderSandbox {
    /// The allow list of a reader process.
    #[must_use]
    pub fn policy(&self) -> SandboxPolicy {
        let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut read = paths(SYSTEM_READ_DIRS);
        read.extend(paths(DEVICE_READ_PATHS));
        read.push(self.shim.clone());
        read.extend(self.objects.iter().cloned());
        let mut execute = paths(LOADER_DIRS);
        execute.push(self.git.clone());
        SandboxPolicy {
            read,
            write: paths(DEVICE_WRITE_PATHS),
            execute,
            network: false,
            proxy_socket: None,
            callback_socket: None,
            limits: ResourceLimits {
                cpu_secs: Some(READER_CPU_SECS),
                nofile: Some(DEFAULT_CONSOLE_NOFILE),
                ..ResourceLimits::default()
            },
        }
    }

    /// A confined `git <safety switches> <args>` against the shim.
    #[must_use]
    pub fn command(&self, args: &[&str]) -> Command {
        let mut git_dir = OsString::from(GIT_DIR_OPTION);
        git_dir.push(&self.shim);
        let mut git_args = vec![git_dir];
        git_args.extend(SAFETY_ARGS.iter().chain(args).map(OsString::from));
        let policy = self.policy();
        let spec = HelperSpec {
            policy: &policy,
            working_dir: &self.shim,
            env: READER_ENV,
        };
        let mut command = self.bubblewrap.command();
        command
            .args(helper_bwrap_args(
                &self.trampoline,
                &spec,
                self.git.as_os_str(),
                &git_args,
            ))
            .current_dir(LAUNCHER_WORKING_DIR)
            .env_clear();
        command
    }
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
