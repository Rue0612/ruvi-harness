//! `ruvi-harness-sandbox`: zero-trust OS sandbox and security policy crate
//! (Ruvi ADRs 0006, 0008, 0009, and 0015).
//!
//! Pure security crate with zero UI, daemon, or LLM logic:
//! - [`AgentSandbox`] / [`SandboxPolicy`] / [`ResourceLimits`]: allow-list
//!   construction, resource limits, and trampoline argument codec.
//! - [`exec`]: Landlock and system call filter trampoline (`sandbox-exec`,
//!   decision 0011), fail-closed on unsupported kernels and platforms.
//! - [`bwrap`]: top-level `bwrap --unshare-all` + Landlock launcher for Zones A
//!   and C with read-only config/hook overlays, canary `.env` mounting, and
//!   hard timeout process-tree kill.
//! - [`bounded_line`]: platform-independent bounded newline-delimited frame
//!   reader shared across IPC and stdio boundaries.
//! - [`capped_pipe`]: platform-independent capped pipe reader and [`std::io::sink`]
//!   drainer shared across subprocess runners.
//! - [`mcp_bridge`]: `mcp-bridge`, the bounded stdio ↔ MCP-socket bridge an
//!   agent in Zone A starts as its MCP server.
//! - [`canary`]: canary token generation, `.env` honeypot substitution, and
//!   outbound secret scanning.
//! - [`console`]: Tier 0/1/2 console policy broker and Plan vs. Build
//!   command enforcement.
//! - [`cargo_shim`]: pure classification policy of the `cargo` command shim
//!   (build/test/lint allow-list, offline, fail-closed denies).
//! - [`git_shim`]: pure classification policy of the Zone A `git` command shim
//!   (read-only allow-list, mandatory safety arguments, fail-closed denies).
//! - [`Sandboxes`]: the one place that makes sandboxes, from a plain
//!   [`SandboxRequest`].
//! - [`egress_proxy`]: single-parse strict ASCII egress allowlist proxy,
//!   public-IP anti-DNS-rebinding filter, proxy-side API key injection, and
//!   Zone A loopback forwarder.
//! - [`path_guard`]: symlink-safe component-wise path canonicalization
//!   (preventing "Overpatch"-style symlink escapes).
//! - [`zones`]: zero-trust three-zone (`Agent`, `Supervisor`, `Console`)
//!   model and single-parse strict ASCII [`zones::EgressHost`] validation
//!   (closing SOCKS5/proxy null-byte allowlist bypasses).

#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

pub mod bounded_line;
mod bubblewrap;
pub mod bwrap;
mod bwrap_args;
mod bwrap_exec;
mod bwrap_specs;
#[cfg(unix)]
mod callback;
pub mod canary;
mod canary_matcher;
mod canary_patterns;
pub mod capped_pipe;
pub mod cargo_shim;
pub mod console;
mod credential_shape;
#[cfg(unix)]
mod egress_bridge;
#[cfg(unix)]
mod egress_forward;
mod egress_policy;
pub mod egress_proxy;
mod egress_proxy_parse;
#[cfg(unix)]
mod egress_request_rules;
#[cfg(unix)]
mod egress_tls;
mod env_file;
mod env_guards;
mod env_overlay;
mod envrc;
mod envrc_word;
pub mod exec;
#[cfg(target_os = "linux")]
mod exec_relay;
pub mod git_shim;
#[cfg(target_os = "linux")]
mod landlock;
#[cfg(unix)]
pub mod mcp_bridge;
pub mod path_guard;
mod place;
mod policy;
#[cfg(unix)]
pub mod private_fs;
mod request;
mod run_stop;
mod running;
#[cfg(target_os = "linux")]
mod seccomp;
mod shim_mounts;
mod short_secret;
mod spawner;
#[cfg(unix)]
pub mod unix_socket;
mod worktree_guards;
pub mod zones;

pub use self::bwrap::{
    BUBBLEWRAP_PROGRAM, DEFAULT_CONSOLE_TIMEOUT, MAX_ZONE_C_OUTPUT_BYTES, PROTECTED_WORKTREE_DIRS,
    PROTECTED_WORKTREE_FILES, RunOutcome, SandboxError, StubGuard, ZoneASpec, ZoneCSpec, ZoneGit,
    is_mount_placeholder,
};
pub use self::canary::{
    CANARY_PREFIX, CanaryRegistry, MAX_ENV_FILE_BYTES, ScanVerdict, SecretScanner,
    build_canary_env, is_sensitive_env_key, write_canary_env_file,
};
pub use self::cargo_shim::{CargoOutputKind, CargoShimDecision, classify_cargo};
pub use self::console::{
    ConsoleDecision, ConsolePolicyBroker, ConsoleRequest, EscalationRequest, ExecutionMode,
    OPAQUE_SHELL_PROGRAMS, TIER0_NATIVE_TOOLS,
};
pub use self::egress_proxy::{
    DEFAULT_HTTP_PORT, DEFAULT_HTTPS_PORT, DEFAULT_PROXY_SOCKET_NAME, EgressPolicy,
    KillSwitchCallback, MAX_PROXY_CONNECTIONS, MAX_PROXY_HEADER_BYTES, MAX_UPSTREAM_RESPONSE_BYTES,
    ProxyParseError, is_public_routable_ip,
};
#[cfg(unix)]
pub use self::egress_proxy::{EgressProxyServer, LoopbackNetBridge};
pub use self::env_guards::is_secret_env_name;
pub use self::env_overlay::HIDDEN_VALUE;
pub use self::envrc::watch_envrc;
pub use self::git_shim::{GIT_SHIM_SAFETY_ARGS, GitShimDecision, classify_git};
pub use self::path_guard::{MAX_SYMLINK_DEPTH, PathEscapeError, confine_path};
pub use self::place::{Sandbox, Sandboxes};
pub use self::policy::{
    AgentSandbox, ArgsError, DEFAULT_CONSOLE_CPU_SECS, DEFAULT_CONSOLE_FSIZE_BYTES,
    DEFAULT_CONSOLE_NOFILE, ResourceLimits, SandboxPolicy, SandboxedCommand,
};
pub use self::request::{Mount, Network, SandboxRequest};
pub use self::run_stop::RunStop;
pub use self::running::{Launch, Output, Pipes, Running};
pub use self::zones::{EgressHost, EgressHostError, Zone};
pub use bwrap_exec::find_executable;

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
/// Trampoline option: `RLIMIT_CPU` cap in seconds.
pub const RLIMIT_CPU_FLAG: &str = "--rlimit-cpu";
/// Trampoline option: `RLIMIT_FSIZE` cap in bytes.
pub const RLIMIT_FSIZE_FLAG: &str = "--rlimit-fsize";
/// Trampoline option: `RLIMIT_NOFILE` cap.
pub const RLIMIT_NOFILE_FLAG: &str = "--rlimit-nofile";
/// Trampoline option: `RLIMIT_AS` address space cap in bytes.
pub const RLIMIT_AS_FLAG: &str = "--rlimit-as";
/// Trampoline option: the agent's egress proxy socket. The trampoline relays a
/// loopback TCP port to it and points the proxy variables
/// ([`PROXY_ENV_VARS`]) of the program at that port (Zone A).
pub const PROXY_SOCKET_FLAG: &str = "--proxy-socket";
/// Fixed path inside Zone A where the directory of the agent's egress proxy is
/// mounted read-only. It holds only [`DEFAULT_PROXY_SOCKET_NAME`].
pub const ZONE_A_PROXY_DIR: &str = "/run/ruvi-harness/proxy";
/// Trampoline option: where to leave the socket that reaches the program's own
/// loopback ports (a sign-in in Zone A). Only valid in a network namespace of
/// its own: the program may then use every port of its loopback.
pub const CALLBACK_SOCKET_FLAG: &str = "--callback-socket";
/// Fixed path inside Zone A of the directory for [`CALLBACK_SOCKET_NAME`].
pub const ZONE_A_CALLBACK_DIR: &str = "/run/ruvi-harness/callback";
/// File name of the socket that reaches the zone's loopback ports.
pub const CALLBACK_SOCKET_NAME: &str = "callback.sock";
/// Fixed path inside Zone A where the agent's private MCP directory is
/// mounted read-only. The directory holds only [`MCP_SOCKET_NAME`], served by
/// the daemon for that one agent, so the socket itself names the caller.
pub const ZONE_A_MCP_DIR: &str = "/run/ruvi-harness/mcp";
/// File name of an agent's MCP socket, inside its MCP directory.
pub const MCP_SOCKET_NAME: &str = "mcp.sock";
/// Separates the trampoline options from the program and its arguments.
pub const PROGRAM_SEPARATOR: &str = "--";
/// Environment variables the trampoline sets to the loopback proxy address
/// when it relays a proxy socket (both spellings: tools read one or the other).
pub const PROXY_ENV_VARS: &[&str] = &["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"];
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
/// build (`cargo` is a `rustup` proxy that reads both). The same list as
/// Ruvi's plugin sandbox: not all of `.cargo`, whose `credentials.toml` and
/// `config.toml` can hold registry tokens.
pub const HOME_TOOLCHAIN_DIRS: &[&str] =
    &[".cargo/bin", ".cargo/registry", ".cargo/git", ".rustup"];
/// DNS resolver configuration; with the network, its target is readable too
/// (it is often a link into `/run`).
pub const RESOLV_CONF: &str = "/etc/resolv.conf";

#[cfg(test)]
#[path = "policy_tests.rs"]
mod policy_tests;
