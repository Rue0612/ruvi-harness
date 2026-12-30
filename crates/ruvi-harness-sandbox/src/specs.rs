//! Zone A and Zone C specification types, policy builders, and
//! mount-stub cleanup.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::egress_proxy::DEFAULT_PROXY_SOCKET_NAME;
use crate::policy::{
    ResourceLimits, SandboxPolicy, append_search_and_toolchain_paths, dedup_policy,
    populate_base_paths,
};
use crate::secret_index::WorktreeSecretIndex;

/// Where a command that builds sees its private `TMPDIR`: short enough for the
/// path of a socket, and where programs that ignore `TMPDIR` write.
pub const COMMAND_TMP: &str = "/tmp";

/// The git directory of one sandboxed worktree. It holds only what the
/// sandbox may read: never the directory the repository's worktrees share.
#[derive(Clone, Copy, Debug)]
pub struct ZoneGit<'a> {
    /// The git directory, mounted read-only.
    pub dir: &'a Path,
    /// A file naming `dir`, mounted read-only over the worktree's `.git`,
    /// which names the shared directory.
    pub link: &'a Path,
}

/// Parameters for launching an agent or driver in Zone A (no network but its proxy).
#[derive(Clone, Copy, Debug)]
pub struct ZoneASpec<'a> {
    /// Isolated Git worktree for this agent.
    pub worktree: &'a Path,
    /// The program may not change the worktree (harness decision `0110`).
    pub read_only_worktree: bool,
    /// The worktree's own git directory.
    pub git: ZoneGit<'a>,
    /// Per-agent private `TMPDIR`.
    pub tmp_dir: &'a Path,
    /// Host directory holding only this agent's `proxy.sock`, mounted read-only
    /// at [`crate::ZONE_A_PROXY_DIR`].
    pub proxy_socket_dir: &'a Path,
    /// Host directory holding only this agent's MCP socket, mounted read-only
    /// at [`crate::ZONE_A_MCP_DIR`]; `None` gives the agent no MCP endpoint.
    pub mcp_socket_dir: Option<&'a Path>,
    /// Empty host directory where the relay leaves a socket that reaches
    /// the zone's own loopback ports, for a sign-in whose answer comes from
    /// the browser. The program may then listen, still on that loopback only.
    pub callback_dir: Option<&'a Path>,
    /// Host `$PATH` directories made readable and executable.
    pub path_var: Option<&'a OsStr>,
    /// Optional `$HOME` for `.cargo` and `.rustup` read/execute access.
    pub home: Option<&'a Path>,
    /// Kernel `rlimit` caps on it.
    pub limits: ResourceLimits,
    /// Explicit environment variables of its environment.
    pub extra_env: &'a [(&'a str, &'a str)],
    /// Extra host paths made readable and executable (an agent's own binary
    /// and the tools it runs that live outside `$PATH`).
    pub tool_paths: &'a [&'a Path],
    /// Host paths mounted read-only at a path of the zone (`(source,
    /// destination)`), such as an agent's private home, and its own login
    /// file placed in it.
    pub read_only_files: &'a [(&'a Path, &'a Path)],
    /// Existing directories mounted writable at a path of the zone
    /// (`(source, destination)`), which may be inside a read-only one.
    pub writable_dirs: &'a [(&'a Path, &'a Path)],
    /// Program names whose every copy on `path_var` is covered by the
    /// harness's command shim; needs `mcp_socket_dir` (shims design §2.4).
    pub shimmed_programs: &'a [&'a str],
    /// Host directories hidden behind an empty read-only directory, such as
    /// git's helper directory, which holds a second copy of `git`.
    pub hidden_dirs: &'a [&'a Path],
    /// Optional canary `.env` overlay mounted read-only over `<worktree>/.env`.
    pub canary_env_file: Option<&'a Path>,
    /// Optional per-worktree secret-file index shared across launches.
    pub secret_index: Option<&'a WorktreeSecretIndex>,
}

impl ZoneASpec<'_> {
    /// Builds the [`SandboxPolicy`] for Zone A.
    #[must_use]
    pub fn policy(&self) -> SandboxPolicy {
        let mut policy = SandboxPolicy {
            limits: self.limits,
            ..SandboxPolicy::default()
        };
        populate_base_paths(&mut policy, self.worktree, self.git.dir, self.tmp_dir);
        if self.read_only_worktree {
            policy.write.retain(|path| path != self.worktree);
            policy.read.push(self.worktree.to_path_buf());
        }
        policy.proxy_socket =
            Some(Path::new(crate::ZONE_A_PROXY_DIR).join(DEFAULT_PROXY_SOCKET_NAME));
        policy.callback_socket = self
            .callback_dir
            .map(|_| Path::new(crate::ZONE_A_CALLBACK_DIR).join(crate::CALLBACK_SOCKET_NAME));
        if let Some(canary) = self.canary_env_file {
            policy.read.push(canary.to_path_buf());
        }
        append_search_and_toolchain_paths(&mut policy, self.worktree, self.path_var, self.home);
        for tool in self.tool_paths {
            policy.read.push(tool.to_path_buf());
            policy.execute.push(tool.to_path_buf());
        }
        policy.read.extend(
            self.read_only_files
                .iter()
                .map(|(_, dest)| dest.to_path_buf()),
        );
        policy.write.extend(
            self.writable_dirs
                .iter()
                .map(|(_, dest)| dest.to_path_buf()),
        );
        dedup_policy(&mut policy);
        policy
    }
}

/// Parameters for running an offline build/test/lint command in Zone C.
#[derive(Clone, Copy, Debug)]
pub struct ZoneCSpec<'a> {
    /// Isolated Git worktree for this agent.
    pub worktree: &'a Path,
    /// The worktree's own git directory.
    pub git: ZoneGit<'a>,
    /// Per-command private `TMPDIR`. A command that builds sees it at
    /// [`COMMAND_TMP`].
    pub tmp_dir: &'a Path,
    /// Optional isolated `CARGO_TARGET_DIR` mounted read-write. A command with
    /// one builds programs and runs them, tests above all, so it may also run
    /// programs and create sockets in its `TMPDIR`, and use its own loopback.
    pub cargo_target_dir: Option<&'a Path>,
    /// Optional canary `.env` overlay mounted read-only over `<worktree>/.env`.
    pub canary_env_file: Option<&'a Path>,
    /// Files that stand read-only at a path of the worktree, in place of what
    /// is there (`(source, destination)`).
    pub fixed_files: &'a [(PathBuf, PathBuf)],
    /// Host `$PATH` directories made readable and executable.
    pub path_var: Option<&'a OsStr>,
    /// Optional `$HOME` for `.cargo` and `.rustup` read/execute access.
    pub home: Option<&'a Path>,
    /// Kernel `rlimit` caps on it.
    pub limits: ResourceLimits,
    /// Hard wall-clock timeout before killing its process tree.
    pub timeout: Duration,
    /// Explicit environment variables of its environment.
    pub extra_env: &'a [(&'a str, &'a str)],
    /// Optional per-worktree secret-file index shared across launches.
    pub secret_index: Option<&'a WorktreeSecretIndex>,
}

/// A program from outside the project that stays open in Zone C.
#[derive(Clone, Copy, Debug)]
pub struct ZoneTool<'a> {
    /// The program, which the sandbox may read and run.
    pub program: &'a Path,
    /// Whether it may open terminals of its own.
    pub terminals: bool,
}

impl ZoneCSpec<'_> {
    /// Where the command sees [`Self::tmp_dir`].
    #[must_use]
    pub fn tmp_inside(&self) -> &Path {
        if self.cargo_target_dir.is_some() {
            Path::new(COMMAND_TMP)
        } else {
            self.tmp_dir
        }
    }

    /// Builds the [`SandboxPolicy`] for Zone C.
    #[must_use]
    pub fn policy(&self) -> SandboxPolicy {
        let mut policy = SandboxPolicy {
            limits: self.limits,
            ..SandboxPolicy::default()
        };
        let tmp_dir = self.tmp_inside();
        populate_base_paths(&mut policy, self.worktree, self.git.dir, tmp_dir);
        if let Some(target_dir) = self.cargo_target_dir {
            policy.execute.push(tmp_dir.to_path_buf());
            policy.write.push(target_dir.to_path_buf());
            // Compiled test binaries, build scripts, and proc-macros run from
            // `CARGO_TARGET_DIR`; Landlock strips `AccessFs::Execute` from `write`.
            policy.execute.push(target_dir.to_path_buf());
        }
        if let Some(canary) = self.canary_env_file {
            policy.read.push(canary.to_path_buf());
        }
        append_search_and_toolchain_paths(&mut policy, self.worktree, self.path_var, self.home);
        dedup_policy(&mut policy);
        policy
    }
}

/// `true` when `path` looks like the host mount point a sandbox creates to guard
/// an absent protected file: a regular, empty file that nobody may write.
#[must_use]
pub fn is_mount_placeholder(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.len() == 0 && meta.permissions().readonly())
}

/// Cleans up mount-point stubs that a sandbox had to create in a writable
/// worktree when binding read-only guards over absent paths.
#[derive(Debug, Default)]
pub struct StubGuard {
    absent_dirs: Vec<PathBuf>,
    absent_files: Vec<PathBuf>,
}

impl StubGuard {
    /// Every path that was not there.
    pub(crate) fn absent(&self) -> impl Iterator<Item = &PathBuf> {
        self.absent_dirs.iter().chain(&self.absent_files)
    }

    pub(crate) fn push_absent_dir(&mut self, path: PathBuf) {
        self.absent_dirs.push(path);
    }

    pub(crate) fn push_absent_file(&mut self, path: PathBuf) {
        self.absent_files.push(path);
    }

    /// Paths of absent directories tracked for post-exit cleanup.
    #[must_use]
    pub fn absent_dirs(&self) -> &[PathBuf] {
        &self.absent_dirs
    }

    /// Paths of absent files tracked for post-exit cleanup.
    #[must_use]
    pub fn absent_files(&self) -> &[PathBuf] {
        &self.absent_files
    }
}

impl Drop for StubGuard {
    fn drop(&mut self) {
        for file in &self.absent_files {
            if let Ok(meta) = fs::symlink_metadata(file)
                && meta.file_type().is_file()
                && meta.len() == 0
            {
                let _ = fs::remove_file(file);
            }
        }
        for dir in &self.absent_dirs {
            if let Ok(meta) = fs::symlink_metadata(dir)
                && meta.file_type().is_dir()
            {
                // `remove_dir` removes only empty directories, never recursive.
                let _ = fs::remove_dir(dir);
            }
        }
    }
}
