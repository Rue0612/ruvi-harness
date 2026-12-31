//! `ruvi-harness-sandbox`: zero-trust OS sandbox and security policy crate
//! (Ruvi ADRs 0006, 0008, 0009, and 0089).
//!
//! Pure security crate with zero UI, daemon, or LLM logic:
//! - [`SandboxPolicy`] / [`ResourceLimits`]: allow-list construction and
//!   resource limits.
//! - [`zone_specs`]: what Zones A and C ask for, with read-only config/hook
//!   overlays, canary `.env` mounting, and hard timeout process-tree kill.
//! - [`bounded_line`]: platform-independent bounded newline-delimited frame
//!   reader shared across IPC and stdio boundaries.
//! - [`slot_limit`]: platform-independent lock-free atomic slot limiter shared
//!   across proxy and daemon connection caps.
//! - [`mcp_bridge`]: `mcp-bridge`, the bounded stdio ↔ MCP-socket bridge an
//!   agent in Zone A starts as its MCP server.
//! - [`canary`]: canary token generation, `.env` honeypot substitution, and
//!   outbound secret scanning.
//! - [`console`]: fail-closed Tier 1 console policy broker and Plan vs. Build
//!   command enforcement (decision 0089).
//! - [`cargo_shim`]: pure classification policy of the `cargo` command shim
//!   (build/test/lint allow-list, offline, fail-closed denies).
//! - [`git_shim`]: pure classification policy of the Zone A `git` command shim
//!   (read-only allow-list, mandatory safety arguments, fail-closed denies).
//! - [`Sandboxes`]: the one place that asks Ruvi's service for sandboxes, with
//!   a plain [`SandboxRequest`]. The harness makes none itself.
//! - [`egress_proxy`]: single-parse strict ASCII egress allowlist proxy,
//!   proxy-side API key injection, and Zone A loopback forwarder. It goes out
//!   through Ruvi's site filter.
//! - [`path_guard`]: symlink-safe component-wise path canonicalization
//!   (preventing "Overpatch"-style symlink escapes).
//! - [`zones`]: zero-trust three-zone (`Agent`, `Supervisor`, `Console`)
//!   model and single-parse strict ASCII [`zones::EgressHost`] validation
//!   (closing SOCKS5/proxy null-byte allowlist bypasses).

#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

// Only on Linux does Ruvi make sandboxes to ask for.
#[cfg(any(target_os = "linux", test))]
mod ask;
pub mod bounded_line;
#[cfg(unix)]
mod callback;
#[cfg(any(target_os = "linux", all(unix, test)))]
mod callback_zone;
pub mod canary;
mod canary_matcher;
mod canary_patterns;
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
#[cfg(unix)]
mod egress_way;
mod env_file;
mod env_guards;
mod env_overlay;
mod envrc;
mod envrc_word;
pub mod git_shim;
mod long_run;
#[cfg(unix)]
pub mod mcp_bridge;
pub mod path_guard;
mod picture;
mod place;
pub mod plain_file;
mod policy;
pub mod private_fs;
mod request;
mod run_capped;
mod run_stop;
mod running;
mod shim_mounts;
mod short_secret;
mod sign_in_port;
pub mod slot_limit;
mod specs;
#[cfg(unix)]
pub mod unix_socket;
mod worktree_guards;
#[cfg(target_os = "linux")]
pub mod zone_relay;
pub mod zone_specs;
pub mod zones;

#[cfg(unix)]
pub use self::callback::send_answer;
pub use self::canary::{
    CANARY_PREFIX, CanaryRegistry, MAX_ENV_FILE_BYTES, ScanVerdict, SecretScanner,
    build_canary_env, is_sensitive_env_key, watch_env, write_canary_env_file,
};
pub use self::cargo_shim::{CargoOutputKind, CargoShimDecision, classify_cargo};
pub use self::console::{ConsoleDecision, ConsolePolicyBroker, ConsoleRequest, ExecutionMode};
pub use self::egress_proxy::{
    DEFAULT_HTTP_PORT, DEFAULT_HTTPS_PORT, DEFAULT_PROXY_SOCKET_NAME, EgressPolicy,
    KillSwitchCallback, MAX_PROXY_CONNECTIONS, MAX_PROXY_HEADER_BYTES, MAX_UPSTREAM_RESPONSE_BYTES,
    ProxyParseError,
};
#[cfg(unix)]
pub use self::egress_proxy::{EgressProxyServer, LoopbackNetBridge};
pub use self::env_guards::is_secret_env_name;
pub use self::env_overlay::HIDDEN_VALUE;
pub use self::envrc::watch_envrc;
pub use self::git_shim::{GIT_SHIM_SAFETY_ARGS, GitShimDecision, classify_git};
pub use self::long_run::LongRun;
pub use self::path_guard::{MAX_SYMLINK_DEPTH, PathEscapeError, confine_path};
pub use self::picture::{PICTURE_FLAG, PictureSpec, look_dirs};
pub use self::place::{Sandbox, Sandboxes};
pub use self::policy::{
    DEFAULT_CONSOLE_CPU_SECS, DEFAULT_CONSOLE_FSIZE_BYTES, DEFAULT_CONSOLE_NOFILE, ResourceLimits,
    SandboxPolicy,
};
pub use self::request::{Mount, Network, SandboxRequest};
pub use self::run_stop::RunStop;
pub use self::running::{Launch, Output, Pipes, Running};
pub use self::sign_in_port::SignInPort;
pub use self::worktree_guards::is_guarded_in_worktree;
pub use self::zone_specs::{
    COMMAND_TMP, DEFAULT_CONSOLE_TIMEOUT, MAX_ZONE_C_OUTPUT_BYTES, PROTECTED_WORKTREE_DIRS,
    PROTECTED_WORKTREE_FILES, RunOutcome, SandboxError, StubGuard, ZoneASpec, ZoneCSpec, ZoneGit,
    ZoneTool, is_mount_placeholder,
};
pub use self::zones::{EgressHost, EgressHostError, Zone};
pub use run_capped::find_executable;
pub use ruvi_plugin_sdk::services::{SERVICES_ENV, SignInListen};

/// First argument of the harness's program when it stands between an agent and
/// its proxy.
pub const ZONE_RELAY_ARG: &str = "zone-relay";
/// Option of the relay: the agent's egress proxy socket. The relay passes a
/// loopback TCP port to it and points the proxy variables
/// ([`PROXY_ENV_VARS`]) of the program at that port (Zone A).
pub const PROXY_SOCKET_FLAG: &str = "--proxy-socket";
/// Fixed path inside Zone A where the directory of the agent's egress proxy is
/// mounted read-only. It holds only [`DEFAULT_PROXY_SOCKET_NAME`].
pub const ZONE_A_PROXY_DIR: &str = "/run/ruvi-harness/proxy";
/// Option of the relay: where to leave the socket that reaches the program's own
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
/// Separates the options of the relay from the program and its arguments.
pub const PROGRAM_SEPARATOR: &str = "--";
/// Environment variables the relay sets to the loopback proxy address
/// when it relays a proxy socket (both spellings: tools read one or the other).
pub const PROXY_ENV_VARS: &[&str] = &["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"];
/// Prefix of what the harness itself writes on the stderr of a sandbox.
pub const REPORT_PREFIX: &str = "ruvi-harness sandbox:";
/// Exit status when the program of a sandbox can't run.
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
#[cfg(test)]
#[path = "policy_tests.rs"]
mod policy_tests;
