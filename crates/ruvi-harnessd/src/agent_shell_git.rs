//! The `shell_git` tool: runs an agent's read-only `git` command in Zone C
//! and answers with its first lines, keeping the full text for `output_read`
//! (command shims design §2, step 2 of §4).
//!
//! Two policies must both allow a command: the shim's [`classify_git`]
//! (read-only subcommands, no global options, nothing that runs a program or
//! writes a file) and the console broker's Tier 1 git rule. The shim's safety
//! arguments switch off `fsmonitor`, hooks, external diff, textconv and the
//! pager; git's own configuration files and colour are switched off through
//! the environment. Whatever repository configuration remains runs inside
//! Zone C, offline and confined, like a build script under `shell_cargo`.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use ruvi_harness_sandbox::{
    ConsoleDecision, ConsolePolicyBroker, ConsoleRequest, DEFAULT_CONSOLE_TIMEOUT, GitShimDecision,
    classify_git,
};
use serde_json::{Value, json};

use crate::agent_shell_cargo::TurnMode;
use crate::agent_zone_c::{
    CommandConsole, CommandSetup, ConsoleRun, ShellAnswer, ZoneCCommand, answer_with, plain_lines,
    string_args,
};

/// Tool name: run one read-only `git` command.
pub const TOOL_SHELL_GIT: &str = "shell_git";
/// Program name the console broker classifies and Zone C runs.
const GIT_PROGRAM: &str = "git";
/// Lines of git output shown before the handle line.
pub const MAX_GIT_LINES: usize = 60;
/// Refusal when the console broker does not allow a silent offline run.
pub const DENY_BROKER: &str = "this git command is not available to agents; use status, diff, log, show, rev-parse, ls-files or blame";
/// Environment for git in Zone C: no system or global configuration, no
/// optional index writes, no prompts, and no colour whatever the repository
/// configures (`GIT_CONFIG_COUNT` entries override repository files).
pub(crate) const GIT_ENV: &[(&str, &str)] = &[
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "color.ui"),
    ("GIT_CONFIG_VALUE_0", "never"),
];

/// One agent's `shell_git` tool.
#[derive(Debug)]
pub struct ShellGit {
    console: Box<dyn CommandConsole>,
    worktree: PathBuf,
    mode: Arc<TurnMode>,
}

impl ShellGit {
    /// The tool for the agent working in `worktree`, running through
    /// `console` and reading the turn's mode from `mode`.
    #[must_use]
    pub fn new(console: Box<dyn CommandConsole>, worktree: PathBuf, mode: Arc<TurnMode>) -> Self {
        Self {
            console,
            worktree,
            mode,
        }
    }

    /// Classifies and runs `arguments` (`{ "args": [...] }`).
    ///
    /// # Errors
    /// A fixed refusal line, or why the run could not start.
    pub fn execute(&self, arguments: &Value) -> Result<ShellAnswer, String> {
        let requested = string_args(TOOL_SHELL_GIT, arguments)?;
        Ok(answer(&self.run(&requested)?))
    }

    /// Runs `requested` (without the leading `git`) when both policies allow
    /// it.
    ///
    /// # Errors
    /// A fixed refusal line, or why the run could not start.
    pub fn run(&self, requested: &[String]) -> Result<ConsoleRun, String> {
        let asked: Vec<&str> = requested.iter().map(String::as_str).collect();
        let args = match classify_git(&asked) {
            GitShimDecision::RunReadOnly { args } => args,
            GitShimDecision::Deny { message } => return Err(message.to_owned()),
        };
        // The broker judges what the agent asked for; the safety arguments
        // the shim adds only take abilities away.
        let request = ConsoleRequest {
            mode: self.mode.get(),
            program: GIT_PROGRAM,
            args: requested,
            cwd: &self.worktree,
            worktree: &self.worktree,
            writable_paths: &[],
            wants_network: false,
        };
        if !matches!(
            ConsolePolicyBroker.evaluate(&request),
            ConsoleDecision::AllowOfflineSandbox { .. }
        ) {
            return Err(DENY_BROKER.to_owned());
        }
        self.console.run(&args)
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_SHELL_GIT,
        "description": "Run a read-only git command (status, diff, log, show, rev-parse, \
                        ls-files or blame) at the worktree root. The history starts at \
                        the version you started from. Answers with the first \
                        lines and a handle for output_read.",
        "inputSchema": {
            "type": "object",
            "required": ["args"],
            "properties": {
                "args": { "type": "array", "items": { "type": "string" } }
            }
        }
    })
}

/// The first lines of the output, a count of the rest, then the status line.
fn answer(run: &ConsoleRun) -> ShellAnswer {
    let text = format!("{}\n{}", run.stdout, run.stderr);
    let mut body = plain_lines(&text, MAX_GIT_LINES);
    let total = text.lines().filter(|line| !line.trim().is_empty()).count();
    if total > MAX_GIT_LINES {
        let rest = total - MAX_GIT_LINES;
        let _ = write!(body, "\n[{rest} more lines in the full output]");
    }
    answer_with(GIT_PROGRAM, &body, run)
}

/// Runs `shell_git` commands for real in the agent's Zone C.
#[derive(Debug)]
pub struct ZoneCGit {
    /// The agent's Zone C.
    pub zone: Arc<ZoneCCommand>,
}

impl CommandConsole for ZoneCGit {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        let setup = CommandSetup {
            program: GIT_PROGRAM,
            target_dir: None,
            home: None,
            env: GIT_ENV,
            timeout: DEFAULT_CONSOLE_TIMEOUT,
        };
        self.zone.run(&setup, args)
    }
}

#[cfg(test)]
#[path = "agent_shell_git_tests.rs"]
mod tests;
