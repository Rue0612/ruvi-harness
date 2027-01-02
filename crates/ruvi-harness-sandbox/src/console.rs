//! Fail-closed Tier 1 Console Policy Broker and Plan vs. Build command
//! enforcement (Ruvi decision 0089).
//!
//! Plan mode read-only guarantees are enforced deterministically by refusing
//! mutating commands before spawning any process — never by prompt
//! instructions alone.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::path_guard::confine_path;

const CARGO_TIER1_READONLY_SUBCOMMANDS: &[&str] = &["metadata"];
const CARGO_TIER1_BUILD_SUBCOMMANDS: &[&str] = &["check", "test", "clippy", "doc", "fmt"];
/// Read-only git subcommands: the command shim's own allow-list, so the shim
/// never offers a subcommand the broker refuses.
const GIT_TIER1_READONLY_SUBCOMMANDS: &[&str] = crate::git_shim::GIT_SHIM_ALLOWED_SUBCOMMANDS;

/// Agent execution mode governing schema filtering and console commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionMode {
    /// Read-only planning and investigation: write tools omitted from schema.
    Plan,
    /// Full build mode: write tools and Tier 1 offline builds/tests allowed.
    Build,
}

/// Request submitted to [`ConsolePolicyBroker::evaluate`].
#[derive(Clone, Debug)]
pub struct ConsoleRequest<'a> {
    /// Active task execution mode (`Plan` or `Build`).
    pub mode: ExecutionMode,
    /// Exact program name (never wrapped in `sh -c`).
    pub program: &'a str,
    /// Exact argument vector passed to `program`.
    pub args: &'a [String],
    /// Requested working directory (confined inside `worktree`).
    pub cwd: &'a Path,
    /// Canonical or logical root of the agent's isolated Git worktree.
    pub worktree: &'a Path,
}

/// Classification outcome from [`ConsolePolicyBroker::evaluate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsoleDecision {
    /// Execute offline inside Zone C (Tier 1).
    AllowOfflineSandbox {
        /// Canonicalized `cwd` inside the agent's worktree.
        cwd: PathBuf,
    },
    /// Reject outright (disallowed program, disallowed subcommand/flag, path
    /// escape, null byte, or Plan violation).
    Deny(String),
}

/// Deterministic fail-closed broker enforcing Tier 1 `cargo` and `git` console
/// policy (Ruvi decision 0089).
#[derive(Clone, Copy, Debug, Default)]
pub struct ConsolePolicyBroker;

impl ConsolePolicyBroker {
    /// Evaluates `req` under fail-closed Tier 1 rules.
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
        classify_program(req, req.program, canon_cwd)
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
        _ => ConsoleDecision::Deny(format!(
            "program `{prog}` is outside the Tier 1 offline allowlist"
        )),
    }
}

fn classify_git(req: &ConsoleRequest<'_>, cwd: PathBuf) -> ConsoleDecision {
    let Some(subcommand) = req.args.first().map(String::as_str) else {
        return ConsoleDecision::Deny("bare `git` invocation is not allowed".to_owned());
    };
    if !GIT_TIER1_READONLY_SUBCOMMANDS.contains(&subcommand) {
        return ConsoleDecision::Deny(format!(
            "`git {subcommand}` is outside read-only Tier 1 git subcommands"
        ));
    }
    let opts = options_before_separator(&req.args[1..]);
    let has_dangerous_flag = opts
        .iter()
        .any(|arg| crate::git_shim::is_forbidden_option(arg));
    if has_dangerous_flag {
        return ConsoleDecision::Deny(
            "git helper/external-command or output flag is not allowed".to_owned(),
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
        return ConsoleDecision::Deny("bare `cargo` invocation is not allowed".to_owned());
    };
    if subcommand.starts_with('+') || subcommand.starts_with('-') {
        return ConsoleDecision::Deny(
            "leading cargo toolchain/option flag is not allowed".to_owned(),
        );
    }
    let own_args = options_before_separator(rest);
    if own_args.iter().any(|a| is_unsafe_cargo_option(a)) {
        return ConsoleDecision::Deny(
            "`cargo --config` / `-Z` can override rustc-wrapper or runners".to_owned(),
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
    ConsoleDecision::Deny(format!(
        "`cargo {subcommand}` is outside the offline Tier 1 allowlist"
    ))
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

#[cfg(test)]
#[path = "console_tests.rs"]
mod tests;
