//! The sandbox of one agent (Ruvi decision 0008).
//!
//! The harness plugin already runs in Ruvi's plugin sandbox. Each agent it
//! starts is narrowed further with a second, stacked Landlock layer (rights
//! only shrink when layers stack): the agent may change only its own
//! worktree and a private temporary directory, reads the repository's git
//! directory read-only (so the plugin, not the agent, makes commits), and
//! reaches the network only when `agent_network` is on.
//!
//! This module is pure: [`AgentSandbox::policy`] builds the allow list and
//! [`SandboxPolicy::to_args`] turns it into the arguments of the
//! `ruvi-harness sandbox-exec` trampoline ([`exec`]), which applies it to a
//! fresh process and then `exec`s the agent. A fresh process keeps the plugin
//! free of `unsafe` `pre_exec` hooks, the same design as Ruvi's own
//! `ruvi --sandbox-exec`.

pub mod exec;
#[cfg(target_os = "linux")]
mod landlock;
mod policy;

pub use self::policy::{AgentSandbox, ArgsError, SandboxPolicy, SandboxedCommand};

/// First argument that turns `ruvi-harness` into the sandbox trampoline.
pub const SANDBOX_EXEC_ARG: &str = "sandbox-exec";
/// Trampoline option: a path the program may read.
pub const READ_FLAG: &str = "--read";
/// Trampoline option: a path the program may read and change.
pub const WRITE_FLAG: &str = "--write";
/// Trampoline option: a path whose programs may be run.
pub const EXECUTE_FLAG: &str = "--execute";
/// Trampoline option: allow TCP connections and listening.
pub const NETWORK_FLAG: &str = "--network";
/// Separates the trampoline options from the program and its arguments.
pub const PROGRAM_SEPARATOR: &str = "--";
/// Prefix of the line the trampoline writes on stderr before it runs the
/// program, so the plugin's log shows what the kernel enforced.
pub const REPORT_PREFIX: &str = "ruvi-harness sandbox:";
/// Exit status when the trampoline cannot run the program.
pub const SANDBOX_FAILURE_EXIT: i32 = 125;

/// System directories every agent may read: shared libraries, configuration
/// such as `/etc/ssl` and `/etc/resolv.conf`, and runtimes (the same list as
/// Ruvi's plugin sandbox).
pub const SYSTEM_READ_DIRS: &[&str] = &[
    "/usr",
    "/lib",
    "/lib32",
    "/lib64",
    "/bin",
    "/sbin",
    "/etc",
    "/opt",
    "/nix/store",
];
/// Directories that hold the dynamic loader and shared libraries. The kernel
/// checks the execute right when it maps the loader of a program.
pub const LOADER_DIRS: &[&str] = &[
    "/lib",
    "/lib32",
    "/lib64",
    "/usr/lib",
    "/usr/lib32",
    "/usr/lib64",
    "/nix/store",
];
/// Directories of system programs an agent may run.
pub const SYSTEM_EXEC_DIRS: &[&str] = &["/usr", "/bin", "/sbin", "/opt", "/nix/store"];
/// Devices every agent may read.
pub const DEVICE_READ_PATHS: &[&str] = &["/dev/urandom", "/dev/random", "/dev/zero"];
/// Devices every agent may write.
pub const DEVICE_WRITE_PATHS: &[&str] = &["/dev/null"];
/// The agent's own `/proc` entry.
pub const PROC_SELF: &str = "/proc/self";
/// Toolchain directories under `$HOME` an agent may read and run, so it can
/// build (`cargo` is a `rustup` proxy that reads both).
pub const HOME_TOOLCHAIN_DIRS: &[&str] = &[".cargo", ".rustup"];
/// DNS resolver configuration; with the network, its target is readable too
/// (it is often a link into `/run`).
pub const RESOLV_CONF: &str = "/etc/resolv.conf";
/// Directory under the plugin's data directory with one private temporary
/// directory per agent (`TMPDIR` points there).
pub const AGENT_TMP_DIR: &str = "agent-tmp";
/// Global git config of an agent: none, since the agent cannot read the
/// user's home (git stops on an unreadable `~/.gitconfig`).
pub const AGENT_GLOBAL_GIT_CONFIG: &str = "/dev/null";

#[cfg(test)]
#[path = "../sandbox_tests.rs"]
mod tests;
