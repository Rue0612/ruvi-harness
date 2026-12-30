//! What the sandboxes of zero-trust Zones A and C ask for (Ruvi ADR 0009 &
//! ADR 0015).
//!
//! Neither Zone A (agents/drivers) nor Zone C (offline console commands) ever
//! shares the computer's network. Protected worktree paths (`.git`, `.claude`, `.ruvi`,
//! `.mcp.json`, `.envrc`) are mounted read-only on top of the writable
//! worktree, including empty read-only overlays over absent paths (preventing
//! CVE-2026-25725).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::long_run::LongRun;
use crate::path_guard::PathEscapeError;
use crate::place::{Sandbox, Sandboxes};
use crate::policy::SandboxPolicy;
use crate::request::{Mount, Network, SandboxRequest};
use crate::run_capped::wait_with_timeout;
use crate::run_stop::RunStop;
use crate::worktree_guards::{collect_worktree_guards, fix_file};

pub use crate::run_capped::MAX_ZONE_C_OUTPUT_BYTES;
pub use crate::specs::{
    COMMAND_TMP, StubGuard, ZoneASpec, ZoneCSpec, ZoneGit, ZoneTool, is_mount_placeholder,
};

/// Default wall-clock timeout for Zone C console commands.
pub const DEFAULT_CONSOLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Worktree directories mounted read-only (with an empty overlay if absent).
pub const PROTECTED_WORKTREE_DIRS: &[&str] = &[".claude", ".ruvi", ".cargo"];
/// Worktree files mounted read-only (overlaid with `/dev/null` if absent).
pub const PROTECTED_WORKTREE_FILES: &[&str] = &[
    ".mcp.json",
    WORKTREE_DOT_ENVRC,
    ".gitattributes",
    ".gitmodules",
];
/// Worktree `.git` entry protected read-only inside the sandbox.
pub(crate) const WORKTREE_DOT_GIT: &str = ".git";
/// Worktree `.env` file overlaid with canary values in Zones A and C.
pub(crate) const WORKTREE_DOT_ENV: &str = ".env";
/// Worktree direnv script, which shows nothing in Zones A and C.
pub(crate) const WORKTREE_DOT_ENVRC: &str = ".envrc";

/// Why a sandbox launch failed.
#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    /// Nobody to ask for a sandbox (fail-closed: never run unconfined).
    #[error("only Ruvi makes the sandboxes, and it didn't start this harness")]
    NoService,
    /// Platform does not support Linux sandboxes.
    #[error("sandboxes are only supported on Linux")]
    UnsupportedPlatform,
    /// A path violated worktree confinement or used a symlink escape.
    #[error(transparent)]
    PathEscape(#[from] PathEscapeError),
    /// Host filesystem or process spawning failure.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Command shims need the agent's MCP socket to reach the daemon.
    #[error("command shims need the agent's MCP socket")]
    ShimWithoutMcp,
    /// Command shims cannot hide the real toolchains in a mounted home.
    #[error("command shims cannot run with the toolchain home mounted")]
    ShimWithToolchainHome,
    /// A fixed file would stand outside the worktree, or uncover what is hidden
    /// or read-only in it.
    #[error("cannot put a fixed file at `{}`", .0.display())]
    FixedFile(PathBuf),
    /// A shimmed program sits where the agent can write, so no mount hides it.
    #[error("cannot cover `{program}` at {}: the agent can write there", path.display())]
    ShimUncoverable {
        /// The shimmed program name.
        program: String,
        /// Where it was found.
        path: PathBuf,
    },
}

/// Output and exit status of a Zone C sandboxed command run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOutcome {
    /// Process exit code, or `None` if killed by signal or timeout.
    pub exit_code: Option<i32>,
    /// Captured standard output bytes (capped at [`MAX_ZONE_C_OUTPUT_BYTES`]).
    pub stdout: Vec<u8>,
    /// Captured standard error bytes (capped at [`MAX_ZONE_C_OUTPUT_BYTES`]).
    pub stderr: Vec<u8>,
    /// `true` when the command exceeded its wall-clock timeout and its
    /// process tree was terminated.
    pub timed_out: bool,
}

impl Sandboxes {
    /// The sandbox of an agent or a driver running `program` in Zone A. The
    /// relay passes its `proxy.sock` on a loopback port and exports it as
    /// `HTTP_PROXY`/`HTTPS_PROXY`. Keep the guard until the program ended:
    /// dropping it removes what the mounts left in the worktree.
    ///
    /// # Errors
    /// The sandbox can't be made, or would not cover what it must.
    pub fn zone_a(
        &self,
        spec: &ZoneASpec<'_>,
        program: &OsStr,
        args: &[OsString],
    ) -> Result<(Sandbox, StubGuard), SandboxError> {
        self.check()?;
        let (request, guard) = self.zone_a_request(spec, program, args)?;
        Ok((self.sandbox(request), guard))
    }

    /// Runs a command in Zone C with a wall-clock timeout, which kills its
    /// whole process tree.
    ///
    /// # Errors
    /// The sandbox can't be made or started.
    pub fn run_zone_c(
        &self,
        spec: &ZoneCSpec<'_>,
        program: &OsStr,
        args: &[OsString],
    ) -> Result<RunOutcome, SandboxError> {
        self.run_zone_c_until(spec, program, args, None, &RunStop::default())
    }

    /// Like [`Self::run_zone_c`], ended early by `stop`, and with `input` as
    /// the program's standard input when given, for a program that writes a
    /// file: the write stays confined to Zone C's writable paths, whatever
    /// links the path goes through.
    ///
    /// # Errors
    /// The sandbox can't be made or started.
    pub fn run_zone_c_until(
        &self,
        spec: &ZoneCSpec<'_>,
        program: &OsStr,
        args: &[OsString],
        input: Option<&[u8]>,
        stop: &RunStop,
    ) -> Result<RunOutcome, SandboxError> {
        self.check()?;
        let (request, _guard) = zone_c_request(spec, program, args)?;
        let mut sandbox = self.sandbox(request);
        let input = input.map(<[u8]>::to_vec);
        Ok(wait_with_timeout(&mut sandbox, spec.timeout, input, stop)?)
    }

    /// Starts `tool` in Zone C and lets it run until something ends it: the
    /// moment `ends_at`, one of `stops` or a drop. What must outlast it, such as its
    /// temporary directory, goes in `kept`.
    ///
    /// # Errors
    /// The sandbox can't be made or started.
    pub fn open_zone_c(
        &self,
        spec: &ZoneCSpec<'_>,
        tool: &ZoneTool<'_>,
        ends: (Instant, &[RunStop]),
        kept: impl Send + 'static,
    ) -> Result<LongRun, SandboxError> {
        self.check()?;
        let (mut request, guard) = zone_c_request(spec, tool.program.as_os_str(), &[])?;
        // Mounted too, in case another mount covers the place it is in.
        let itself = Mount::read_only(tool.program);
        request.mounts.insert(tool.program.to_path_buf(), itself);
        request.read.push(tool.program.to_path_buf());
        request.execute.push(tool.program.to_path_buf());
        request.terminals = tool.terminals;
        let mut sandbox = self.sandbox(request);
        Ok(LongRun::start(&mut sandbox, ends, (guard, kept))?)
    }

    /// Fail-closed: nothing is prepared for a sandbox that nobody would make.
    fn check(&self) -> Result<(), SandboxError> {
        if !cfg!(target_os = "linux") {
            return Err(SandboxError::UnsupportedPlatform);
        }
        if !self.available() {
            return Err(SandboxError::NoService);
        }
        Ok(())
    }

    /// What an agent or driver in Zone A may see and do.
    pub(crate) fn zone_a_request(
        &self,
        spec: &ZoneASpec<'_>,
        program: &OsStr,
        args: &[OsString],
    ) -> Result<(SandboxRequest, StubGuard), SandboxError> {
        let mut policy = spec.policy();
        let shims = crate::shim_mounts::shim_mounts(spec, &policy.write)?;
        let mut mounts = BTreeMap::new();
        let mut guard = collect_worktree_guards(
            &mut mounts,
            spec.worktree,
            spec.git.link,
            spec.canary_env_file,
            spec.secret_index,
        )?;
        if spec.read_only_worktree {
            // The program can't make what isn't there, and neither could the
            // sandbox, to cover it.
            for path in guard.absent() {
                mounts.remove(path);
            }
            guard = StubGuard::default();
        }
        for dir in spec.hidden_dirs {
            mounts.insert(dir.to_path_buf(), Mount::nothing());
        }
        let mut read_only = |source: &Path, dest: &Path| {
            mounts.insert(dest.to_path_buf(), Mount::read_only(source));
        };
        for (source, dest) in spec.read_only_files {
            read_only(source, dest);
        }
        for dest in &shims {
            read_only(&self.own_program, dest);
        }
        read_only(spec.proxy_socket_dir, Path::new(crate::ZONE_A_PROXY_DIR));
        if let Some(mcp_dir) = spec.mcp_socket_dir {
            read_only(mcp_dir, Path::new(crate::ZONE_A_MCP_DIR));
            // The agent starts `<own program> mcp-bridge` as its MCP server.
            policy.read.push(self.own_program.clone());
            policy.execute.push(self.own_program.clone());
        }
        // Mounted writable for the relay, which may make the socket there and
        // nothing else, and then gives that right up.
        let callback = spec
            .callback_dir
            .map(|dir| (dir, Path::new(crate::ZONE_A_CALLBACK_DIR)));
        for (source, dest) in spec.writable_dirs.iter().copied().chain(callback) {
            mounts.insert(dest.to_path_buf(), Mount::writable(source));
        }
        let env = zone_env(spec.path_var, spec.tmp_dir, None, spec.extra_env);
        let request = zone_request(policy, mounts, env, spec.worktree, (program, args));
        Ok((request, guard))
    }
}

/// What an offline console command in Zone C may see and do.
pub(crate) fn zone_c_request(
    spec: &ZoneCSpec<'_>,
    program: &OsStr,
    args: &[OsString],
) -> Result<(SandboxRequest, StubGuard), SandboxError> {
    let mut mounts = BTreeMap::new();
    let guard = collect_worktree_guards(
        &mut mounts,
        spec.worktree,
        spec.git.link,
        spec.canary_env_file,
        spec.secret_index,
    )?;
    for (source, dest) in spec.fixed_files {
        fix_file(&mut mounts, spec.worktree, source, dest)?;
    }
    let target_dir = spec.cargo_target_dir;
    let tmp_dir = spec.tmp_inside();
    let env = zone_env(spec.path_var, tmp_dir, target_dir, spec.extra_env);
    let program = (program, args);
    let policy = spec.policy();
    if target_dir.is_some() {
        keep_visible(&mut mounts, &policy, tmp_dir);
        mounts.insert(tmp_dir.to_path_buf(), Mount::writable(spec.tmp_dir));
    }
    let mut request = zone_request(policy, mounts, env, spec.worktree, program);
    if target_dir.is_some() {
        request.network = Network::Own {
            sockets: tmp_dir.to_path_buf(),
        };
    }
    Ok((request, guard))
}

/// Mounts what `policy` names inside `covered` where it is, so that the mount
/// over `covered` doesn't hide it.
fn keep_visible(mounts: &mut BTreeMap<PathBuf, Mount>, policy: &SandboxPolicy, covered: &Path) {
    let inside = |path: &&PathBuf| *path != covered && path.starts_with(covered) && path.exists();
    for path in policy.write.iter().filter(inside) {
        let mount = || Mount::writable(path);
        mounts.entry(path.clone()).or_insert_with(mount);
    }
    let read = policy.read.iter().chain(&policy.execute);
    for path in read.filter(inside) {
        let mount = || Mount::read_only(path);
        mounts.entry(path.clone()).or_insert_with(mount);
    }
}

/// The environment of both zones, with `extra` last.
fn zone_env(
    path_var: Option<&OsStr>,
    tmp_dir: &Path,
    cargo_target_dir: Option<&Path>,
    extra: &[(&str, &str)],
) -> Vec<(OsString, OsString)> {
    let mut env = vec![
        ("TMPDIR", tmp_dir.as_os_str()),
        ("GIT_CONFIG_GLOBAL", OsStr::new(crate::NO_GLOBAL_CONFIG)),
    ];
    if let Some(path) = path_var {
        env.insert(0, ("PATH", path));
    }
    env.extend(cargo_target_dir.map(|dir| ("CARGO_TARGET_DIR", dir.as_os_str())));
    env.extend(extra.iter().map(|(key, value)| (*key, OsStr::new(*value))));
    env.into_iter()
        .map(|(key, value)| (key.into(), value.to_owned()))
        .collect()
}

fn zone_request(
    policy: SandboxPolicy,
    mounts: BTreeMap<PathBuf, Mount>,
    env: Vec<(OsString, OsString)>,
    worktree: &Path,
    (program, args): (&OsStr, &[OsString]),
) -> SandboxRequest {
    let network = policy
        .proxy_socket
        .map_or(Network::None, |socket| Network::Proxy {
            socket,
            callback: policy.callback_socket,
        });
    SandboxRequest {
        program: program.to_owned(),
        args: args.to_vec(),
        env,
        working_dir: worktree.to_path_buf(),
        read: policy.read,
        write: policy.write,
        execute: policy.execute,
        mounts,
        network,
        terminals: false,
        limits: policy.limits,
    }
}

#[cfg(test)]
#[path = "zone_specs_tests.rs"]
mod tests;
