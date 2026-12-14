//! `ruvi-harness-sandbox`: zero-trust OS sandbox and security policy crate
//! (Ruvi ADRs 0006, 0008, 0009, and 0015).
//!
//! Pure security crate with zero UI, daemon, or LLM logic:
//! - [`AgentSandbox`] / [`SandboxPolicy`]: pure allow-list construction and
//!   trampoline argument codec.
//! - [`exec`]: Landlock sandbox trampoline (`sandbox-exec`), fail-closed on
//!   unsupported kernels and platforms.
//! - [`zones`]: zero-trust three-zone (`Agent`, `Supervisor`, `Console`),
//!   Tier 0/1/2 console policy, and single-parse strict ASCII [`zones::EgressHost`]
//!   validation (closing SOCKS5/proxy null-byte allowlist bypasses).

pub mod exec;
#[cfg(target_os = "linux")]
mod landlock;
mod policy;
pub mod zones;

pub use self::policy::{AgentSandbox, ArgsError, SandboxPolicy, SandboxedCommand};
pub use self::zones::{ConsoleTier, EgressHost, EgressHostError, Zone};

/// First argument that turns `ruvi-harness` / `ruvi-harnessd` into the sandbox
/// trampoline.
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
/// program, so the supervisor log shows what the kernel enforced.
pub const REPORT_PREFIX: &str = "ruvi-harness sandbox:";
/// Exit status when the trampoline cannot run the program.
pub const SANDBOX_FAILURE_EXIT: i32 = 125;
/// `GIT_CONFIG_GLOBAL` passed to git and sandboxed agents so an unreadable or
/// user-specific `~/.gitconfig` never alters behavior.
pub const NO_GLOBAL_CONFIG: &str = "/dev/null";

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
/// Directory under the data directory with one private temporary directory per
/// agent (`TMPDIR` points there).
pub const AGENT_TMP_DIR: &str = "agent-tmp";

#[cfg(test)]
#[path = "policy_tests.rs"]
mod policy_tests;
