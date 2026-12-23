//! Console Policy Broker (Tier 0 / Tier 1 / Tier 2) and Plan vs. Build
//! tool-schema enforcement (Ruvi ADR 0015).
//!
//! Plan mode read-only guarantees are enforced deterministically by omitting
//! write tools from the active tool schema ([`filter_tools_for_mode`]) and
//! refusing mutating commands before spawning any process — never by prompt
//! instructions alone.

use std::path::{Component, Path, PathBuf};

use crate::path_guard::confine_path;

/// Native Rust Tier 0 tools executed directly inside `collective` with zero
/// shell spawning.
pub const TIER0_NATIVE_TOOLS: &[&str] = &[
    "repo_map",
    "read_symbol",
    "read_slice",
    "ast_search",
    "git_status",
    "git_diff",
    "lsp_diagnostics",
];

/// Interactive or shell-wrapper programs that always require Tier 2 human
/// confirmation instead of silent Tier 1 execution.
pub const OPAQUE_SHELL_PROGRAMS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "ksh",
    "ash",
    "cmd",
    "powershell",
    "pwsh",
];

const CARGO_TIER1_READONLY_SUBCOMMANDS: &[&str] = &["metadata"];
const CARGO_TIER1_BUILD_SUBCOMMANDS: &[&str] = &["check", "test", "clippy", "doc", "fmt"];
/// Read-only git subcommands: the command shim's own allow-list, so the shim
/// never offers a subcommand the broker refuses.
const GIT_TIER1_READONLY_SUBCOMMANDS: &[&str] = crate::git_shim::GIT_SHIM_ALLOWED_SUBCOMMANDS;
const READONLY_SEARCH_PROGRAMS: &[&str] = &["rg", "fd"];
const OFFLINE_TEST_RUNNERS: &[&str] = &["pytest", "ctest"];

/// Agent execution mode governing schema filtering and console commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExecutionMode {
    /// Read-only planning and investigation: write tools omitted from schema.
    Plan,
    /// Full build mode: write tools and Tier 1 offline builds/tests allowed.
    Build,
}

/// Access class of a tool exposed to an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolAccess {
    /// Reads files, AST symbols, diagnostics, or status without mutating state.
    ReadOnly,
    /// Writes files, applies patches, or runs mutating commands.
    Write,
}

/// Minimal tool descriptor used to filter active schemas by [`ExecutionMode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolDescriptor {
    /// Tool identifier in the agent's active schema.
    pub name: String,
    /// Whether invoking this tool can mutate state.
    pub access: ToolAccess,
}

/// Failure authorizing an individual tool invocation against [`ExecutionMode`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ToolAuthError {
    /// Write tool called while the task is in [`ExecutionMode::Plan`].
    #[error("write tool `{0}` is forbidden in Plan mode")]
    WriteForbiddenInPlan(String),
}

/// Filters `tools` for `mode`, omitting all [`ToolAccess::Write`] tools when
/// `mode` is [`ExecutionMode::Plan`].
#[must_use]
pub fn filter_tools_for_mode(mode: ExecutionMode, tools: &[ToolDescriptor]) -> Vec<ToolDescriptor> {
    match mode {
        ExecutionMode::Build => tools.to_vec(),
        ExecutionMode::Plan => tools
            .iter()
            .filter(|t| t.access == ToolAccess::ReadOnly)
            .cloned()
            .collect(),
    }
}

/// Verifies a single tool call against `mode` (fail-closed enforcement behind
/// schema omission).
pub fn authorize_tool_call(
    mode: ExecutionMode,
    tool: &ToolDescriptor,
) -> Result<(), ToolAuthError> {
    if mode == ExecutionMode::Plan && tool.access == ToolAccess::Write {
        return Err(ToolAuthError::WriteForbiddenInPlan(tool.name.clone()));
    }
    Ok(())
}

/// Request submitted to [`ConsolePolicyBroker::evaluate`].
#[derive(Clone, Debug)]
pub struct ConsoleRequest<'a> {
    /// Active task execution mode (`Plan` or `Build`).
    pub mode: ExecutionMode,
    /// Exact program name or path (never wrapped in `sh -c`).
    pub program: &'a str,
    /// Exact argument vector passed to `program`.
    pub args: &'a [String],
    /// Requested working directory (confined inside `worktree`).
    pub cwd: &'a Path,
    /// Canonical or logical root of the agent's isolated Git worktree.
    pub worktree: &'a Path,
    /// Paths that would be writable if executed in Zone C.
    pub writable_paths: &'a [PathBuf],
    /// Whether the caller explicitly requested network access.
    pub wants_network: bool,
}

/// Details presented in `ui/confirm` when escalating to Tier 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EscalationRequest {
    /// Exact argv (`[program, args...]`) shown verbatim to the user.
    pub argv: Vec<String>,
    /// Canonicalized working directory inside the worktree.
    pub cwd: PathBuf,
    /// Whether network access was requested.
    pub network: bool,
    /// Paths that would be writable during execution.
    pub writable_paths: Vec<PathBuf>,
    /// Why Tier 0/1 did not permit silent execution.
    pub reason: String,
    /// Worst-case blast radius shown in the confirmation dialog.
    pub blast_radius: String,
}

/// Classification outcome from [`ConsolePolicyBroker::evaluate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsoleDecision {
    /// Execute natively inside `collective` with zero shell spawning (Tier 0).
    AllowNative {
        /// Tier 0 native tool identifier.
        tool: String,
    },
    /// Execute offline inside Zone C `bwrap + Landlock` (Tier 1).
    AllowOfflineSandbox {
        /// Canonicalized `cwd` inside the agent's worktree.
        cwd: PathBuf,
    },
    /// Pause and prompt human approval via `ui/confirm` (Tier 2).
    Escalate(EscalationRequest),
    /// Reject outright without escalating (path escape, null byte, or Plan
    /// violation).
    Deny(String),
}

/// Deterministic broker enforcing Tier 0 / Tier 1 / Tier 2 console policy.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConsolePolicyBroker;

impl ConsolePolicyBroker {
    /// Evaluates `req` under fail-closed Tier 0/1/2 rules.
    #[must_use]
    pub fn evaluate(&self, req: &ConsoleRequest<'_>) -> ConsoleDecision {
        if req.program.is_empty()
            || req.program.as_bytes().contains(&0)
            || req.args.iter().any(|a| a.as_bytes().contains(&0))
        {
            return ConsoleDecision::Deny(
                "program and arguments must be non-empty without null bytes".to_owned(),
            );
        }
        let canon_cwd = match confine_path(req.worktree, req.cwd) {
            Ok(cwd) => cwd,
            Err(err) => return ConsoleDecision::Deny(format!("cwd escapes worktree: {err}")),
        };
        if Path::new(req.program)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return ConsoleDecision::Deny("program path cannot contain `..`".to_owned());
        }
        if !req.program.contains(['/', '\\']) && TIER0_NATIVE_TOOLS.contains(&req.program) {
            return ConsoleDecision::AllowNative {
                tool: req.program.to_owned(),
            };
        }
        if req.wants_network {
            return escalate(
                req,
                canon_cwd,
                "command requested network access",
                "may reach external network endpoints if approved",
            );
        }
        let Some(prog_name) = Path::new(req.program).file_name().and_then(|s| s.to_str()) else {
            return ConsoleDecision::Deny("invalid program filename".to_owned());
        };
        if OPAQUE_SHELL_PROGRAMS.contains(&prog_name) {
            return escalate(
                req,
                canon_cwd,
                "opaque shell invocation requires human approval",
                "arbitrary shell command inside worktree",
            );
        }
        if req.program.contains(['/', '\\']) {
            return escalate(
                req,
                canon_cwd,
                "path-qualified program is outside the Tier 1 allowlist",
                "executes an explicit binary path instead of a trusted PATH command",
            );
        }
        classify_program(req, prog_name, canon_cwd)
    }
}

/// Separates options from positional/pass-through arguments at `--`.
const OPTIONS_END: &str = "--";

/// Returns the argument slice preceding the first `--` separator.
fn options_before_separator(args: &[String]) -> &[String] {
    let end = args
        .iter()
        .position(|arg| arg == OPTIONS_END)
        .unwrap_or(args.len());
    &args[..end]
}

fn classify_program(req: &ConsoleRequest<'_>, prog: &str, cwd: PathBuf) -> ConsoleDecision {
    match prog {
        "git" => classify_git(req, cwd),
        "cargo" => classify_cargo(req, cwd),
        "rustfmt" => classify_rustfmt(req, cwd),
        p if READONLY_SEARCH_PROGRAMS.contains(&p) => classify_search(req, p, cwd),
        p if OFFLINE_TEST_RUNNERS.contains(&p) => {
            if req.mode == ExecutionMode::Build {
                ConsoleDecision::AllowOfflineSandbox { cwd }
            } else {
                ConsoleDecision::Deny(format!("`{prog}` is forbidden in Plan mode"))
            }
        }
        _ => escalate(
            req,
            cwd,
            format!("program `{prog}` is outside the Tier 1 offline allowlist"),
            "executes non-allowlisted binary inside isolated worktree",
        ),
    }
}

fn classify_git(req: &ConsoleRequest<'_>, cwd: PathBuf) -> ConsoleDecision {
    let Some(subcommand) = req.args.first().map(String::as_str) else {
        return escalate(
            req,
            cwd,
            "bare `git` invocation",
            "reads or mutates git state",
        );
    };
    if !GIT_TIER1_READONLY_SUBCOMMANDS.contains(&subcommand) {
        return escalate(
            req,
            cwd,
            format!("`git {subcommand}` is outside read-only Tier 1 git subcommands"),
            "may alter git config, hooks, branches, or run external helpers",
        );
    }
    let opts = options_before_separator(&req.args[1..]);
    let has_dangerous_flag = opts
        .iter()
        .any(|arg| crate::git_shim::is_forbidden_option(arg));
    if has_dangerous_flag {
        return escalate(
            req,
            cwd,
            "git helper/external-command or output flag requires approval",
            "may invoke arbitrary external helper binary or write files",
        );
    }
    ConsoleDecision::AllowOfflineSandbox { cwd }
}

fn classify_cargo(req: &ConsoleRequest<'_>, cwd: PathBuf) -> ConsoleDecision {
    if let Err(err) =
        validate_cargo_manifest_paths(req.worktree, options_before_separator(req.args))
    {
        return ConsoleDecision::Deny(err);
    }
    let Some((subcommand, rest)) = req.args.split_first() else {
        return escalate(
            req,
            cwd,
            "bare `cargo` invocation",
            "invokes cargo build system",
        );
    };
    if subcommand.starts_with('+') || subcommand.starts_with('-') {
        return escalate(
            req,
            cwd,
            "leading cargo toolchain/option flag requires approval",
            "may select custom toolchain or override build behavior",
        );
    }
    let own_args = options_before_separator(rest);
    if own_args.iter().any(|a| is_unsafe_cargo_option(a)) {
        return escalate(
            req,
            cwd,
            "`cargo --config` / `-Z` can override rustc-wrapper or runners",
            "may execute arbitrary wrapper commands during build",
        );
    }
    let has_passthrough = own_args.len() < rest.len();
    if CARGO_TIER1_READONLY_SUBCOMMANDS.contains(&subcommand.as_str())
        || (subcommand == "fmt" && !has_passthrough && own_args.iter().any(|a| a == "--check"))
    {
        return ConsoleDecision::AllowOfflineSandbox { cwd };
    }
    if CARGO_TIER1_BUILD_SUBCOMMANDS.contains(&subcommand.as_str()) {
        return if req.mode == ExecutionMode::Build {
            ConsoleDecision::AllowOfflineSandbox { cwd }
        } else {
            ConsoleDecision::Deny(format!("`cargo {subcommand}` is forbidden in Plan mode"))
        };
    }
    escalate(
        req,
        cwd,
        format!("`cargo {subcommand}` is outside the offline Tier 1 allowlist"),
        "may fetch crates, mutate dependencies, or run arbitrary binaries",
    )
}

fn is_unsafe_cargo_option(arg: &str) -> bool {
    if arg == "--config" || arg.starts_with("--config=") {
        return true;
    }
    !arg.starts_with("--")
        && arg
            .strip_prefix('-')
            .is_some_and(|cluster| cluster.contains('Z'))
}

fn validate_cargo_manifest_paths(worktree: &Path, args: &[String]) -> Result<(), String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let candidate = if let Some(val) = arg.strip_prefix("--manifest-path=") {
            val
        } else if arg == "--manifest-path" {
            iter.next()
                .map(String::as_str)
                .ok_or_else(|| "`--manifest-path` requires a value".to_owned())?
        } else {
            continue;
        };
        confine_path(worktree, Path::new(candidate))
            .map_err(|err| format!("`--manifest-path` escapes worktree: {err}"))?;
    }
    Ok(())
}

fn classify_rustfmt(req: &ConsoleRequest<'_>, cwd: PathBuf) -> ConsoleDecision {
    let own_args = options_before_separator(req.args);
    let has_forbidden_flag = own_args.iter().any(|a| {
        matches!(a.as_str(), "--emit" | "--config-path" | "--backup")
            || a.starts_with("--emit=")
            || a.starts_with("--config-path=")
    });
    if has_forbidden_flag {
        return if req.mode == ExecutionMode::Plan {
            ConsoleDecision::Deny(
                "`rustfmt` with `--emit`, `--config-path`, or `--backup` is forbidden in Plan mode"
                    .to_owned(),
            )
        } else {
            escalate(
                req,
                cwd,
                "`rustfmt` output or config-path override requires approval",
                "may read external rustfmt config or write files/backups",
            )
        };
    }
    let check_only = own_args.iter().any(|a| a == "--check");
    if check_only || req.mode == ExecutionMode::Build {
        ConsoleDecision::AllowOfflineSandbox { cwd }
    } else {
        ConsoleDecision::Deny(
            "mutating `rustfmt` without `--check` is forbidden in Plan mode".to_owned(),
        )
    }
}

fn classify_search(req: &ConsoleRequest<'_>, prog: &str, cwd: PathBuf) -> ConsoleDecision {
    let opts = options_before_separator(req.args);
    let executes_external = opts
        .iter()
        .any(|arg| is_dangerous_search_arg(prog, arg.as_str()));
    if executes_external {
        return escalate(
            req,
            cwd,
            "search command executes external subprocesses per match",
            "spawns arbitrary helper commands over matched files",
        );
    }
    ConsoleDecision::AllowOfflineSandbox { cwd }
}

fn is_dangerous_search_arg(prog: &str, arg: &str) -> bool {
    if let Some(long) = arg.strip_prefix("--") {
        let name = long.split_once('=').map_or(long, |(n, _)| n);
        return match prog {
            "fd" => matches!(name, "exec" | "exec-batch"),
            "rg" => matches!(name, "pre" | "pre-glob" | "search-zip" | "hostname-bin"),
            _ => matches!(
                name,
                "pre" | "pre-glob" | "search-zip" | "hostname-bin" | "exec" | "exec-batch"
            ),
        };
    }
    let Some(short_cluster) = arg.strip_prefix('-').filter(|s| !s.is_empty()) else {
        return false;
    };
    match prog {
        "fd" => short_cluster.contains(['x', 'X']),
        "rg" => short_cluster.contains('z'),
        _ => short_cluster.contains(['x', 'X', 'z']),
    }
}

fn escalate(
    req: &ConsoleRequest<'_>,
    cwd: PathBuf,
    reason: impl Into<String>,
    blast_radius: impl Into<String>,
) -> ConsoleDecision {
    let mut argv = Vec::with_capacity(1 + req.args.len());
    argv.push(req.program.to_owned());
    argv.extend(req.args.iter().cloned());
    ConsoleDecision::Escalate(EscalationRequest {
        argv,
        cwd,
        network: req.wants_network,
        writable_paths: req.writable_paths.to_vec(),
        reason: reason.into(),
        blast_radius: blast_radius.into(),
    })
}

#[cfg(test)]
#[path = "console_tests.rs"]
mod tests;
