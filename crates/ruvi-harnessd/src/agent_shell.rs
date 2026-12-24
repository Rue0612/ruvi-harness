//! The `shell` tool: runs any command line of an agent in Zone C, after the
//! user allows it (harness decision `0015`).
//!
//! The console broker puts a shell in Tier 2, so the user of the running turn
//! sees the whole command first. Zone C has no network and no login; the
//! command can change only the agent's worktree and build directory. Each
//! command starts fresh at the worktree root. Plan mode neither lists nor
//! runs the tool.

use std::path::PathBuf;
use std::sync::Arc;

use collective::compact::clean_line;
use ruvi_harness_sandbox::{
    ConsoleDecision, ConsolePolicyBroker, ConsoleRequest, ExecutionMode, REPORT_PREFIX,
};
use serde_json::{Value, json};

use crate::agent_confirm::INPUT_LIMIT;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_shell_git::GIT_ENV;
use crate::agent_turn_asks::TurnAsks;
use crate::agent_zone_c::{CommandConsole, ConsoleRun, ShellAnswer, answer_with};
use crate::backend::permission::{PermissionDecision, PermissionRequest};

/// Tool name: run one command line.
pub const TOOL_SHELL: &str = "shell";
/// The shell that reads the command line, resolved from the daemon's `PATH`.
const SHELL_PROGRAM: &str = "bash";
/// Makes the shell run its next argument.
const SHELL_COMMAND_ARG: &str = "-c";
/// First lines of long output shown before the count of what is left out.
pub const HEAD_LINES: usize = 20;
/// Last lines of long output shown after that count.
pub const TAIL_LINES: usize = 40;
/// What the question says about the command.
const ASK_SUMMARY: &str = "Runs with no network and can only change the agent's worktree";
/// Refusal in Plan mode.
pub const DENY_PLAN: &str = "shell is not available in Plan mode";
/// Refusal when the user said no or could not be asked.
pub const DENY_USER: &str = "the user did not allow this command";
/// Refusal of a command the question would cut.
pub const DENY_TOO_LONG: &str = "this command is too long to show to the user; write it to a \
     script in the worktree and run the script";
/// Refusal of a command with characters the user would not see.
pub const DENY_HIDDEN: &str = "this command has control or invisible characters, which the user \
     could not see; remove them";
/// Characters that draw nothing or reorder the text around them: Unicode's
/// `Default_Ignorable_Code_Point` and the line and paragraph separators.
const HIDDEN_CHARS: &[(char, char)] = &[
    ('\u{ad}', '\u{ad}'),
    ('\u{34f}', '\u{34f}'),
    ('\u{61c}', '\u{61c}'),
    ('\u{115f}', '\u{1160}'),
    ('\u{17b4}', '\u{17b5}'),
    ('\u{180b}', '\u{180f}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{2028}', '\u{202e}'),
    ('\u{2060}', '\u{206f}'),
    ('\u{3164}', '\u{3164}'),
    ('\u{fe00}', '\u{fe0f}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{ffa0}', '\u{ffa0}'),
    ('\u{fff0}', '\u{fff8}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d173}', '\u{1d17a}'),
    ('\u{e0000}', '\u{e0fff}'),
];

/// One agent's `shell` tool.
#[derive(Debug)]
pub struct Shell {
    console: Box<dyn CommandConsole>,
    worktree: PathBuf,
    mode: Arc<TurnMode>,
    asks: Arc<TurnAsks>,
}

impl Shell {
    /// The tool for the agent working in `worktree`, running through
    /// `console`, reading the turn's mode from `mode` and asking through
    /// `asks`.
    #[must_use]
    pub fn new(
        console: Box<dyn CommandConsole>,
        worktree: PathBuf,
        mode: Arc<TurnMode>,
        asks: Arc<TurnAsks>,
    ) -> Self {
        Self {
            console,
            worktree,
            mode,
            asks,
        }
    }

    /// Whether the agent sees the tool now: only in a Build turn.
    #[must_use]
    pub fn is_offered(&self) -> bool {
        self.mode.get() == ExecutionMode::Build
    }

    /// Asks the user about `arguments` (`{ "command": "..." }`) and runs it.
    ///
    /// # Errors
    /// A fixed refusal line, or why the run could not start.
    pub fn execute(&self, arguments: &Value) -> Result<ShellAnswer, String> {
        let command = arguments
            .get("command")
            .and_then(Value::as_str)
            .filter(|command| !command.trim().is_empty())
            .ok_or_else(|| format!("{TOOL_SHELL} requires `command`, a non-empty string"))?;
        if !self.is_offered() {
            return Err(DENY_PLAN.to_owned());
        }
        let input = readable_input(command)?;
        let args = [SHELL_COMMAND_ARG.to_owned(), command.to_owned()];
        if let ConsoleDecision::Deny(reason) = self.classify(&args) {
            return Err(reason);
        }
        let request = PermissionRequest {
            tool: TOOL_SHELL.to_owned(),
            summary: ASK_SUMMARY.to_owned(),
            input,
        };
        if self.asks.ask(request) != PermissionDecision::Allow {
            return Err(DENY_USER.to_owned());
        }
        Ok(answer(&self.console.run(&args)?))
    }

    /// The broker's own checks. It escalates every shell to the user, and
    /// [`Self::execute`] asks whatever tier it answers.
    fn classify(&self, args: &[String]) -> ConsoleDecision {
        ConsolePolicyBroker.evaluate(&ConsoleRequest {
            mode: self.mode.get(),
            program: SHELL_PROGRAM,
            args,
            cwd: &self.worktree,
            worktree: &self.worktree,
            writable_paths: &[],
            wants_network: false,
        })
    }
}

/// The question's input for `command`, when the user can read all of it.
fn readable_input(command: &str) -> Result<Value, String> {
    if command.chars().any(is_hidden) {
        return Err(DENY_HIDDEN.to_owned());
    }
    let input = json!({ "command": command });
    if input.to_string().chars().count() > INPUT_LIMIT {
        return Err(DENY_TOO_LONG.to_owned());
    }
    Ok(input)
}

fn is_hidden(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || HIDDEN_CHARS
            .iter()
            .any(|&(first, last)| (first..=last).contains(&c))
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_SHELL,
        "description": "Run a bash command line at the worktree root, after the user allows it. \
                        There is no network, .git is read-only, and each call starts fresh: \
                        directory changes, variables and background programs do not carry over. \
                        Answers with the first and last lines and a handle for output_read. \
                        Prefer shell_cargo and shell_git when they fit: they do not ask.",
        "inputSchema": {
            "type": "object",
            "required": ["command"],
            "properties": {
                "command": { "type": "string" }
            }
        }
    })
}

/// The output's first and last lines without the sandbox's report, a count of
/// the rest between them, then the status line.
fn answer(run: &ConsoleRun) -> ShellAnswer {
    let lines: Vec<String> = run
        .stdout
        .lines()
        .chain(run.stderr.lines())
        .filter(|line| !line.trim().is_empty() && !line.starts_with(REPORT_PREFIX))
        .map(clean_line)
        .collect();
    let left_out = lines.len().saturating_sub(HEAD_LINES + TAIL_LINES);
    let body = if left_out == 0 {
        lines.join("\n")
    } else {
        format!(
            "{}\n[{left_out} more lines in the full output]\n{}",
            lines[..HEAD_LINES].join("\n"),
            lines[HEAD_LINES + left_out..].join("\n")
        )
    };
    answer_with(TOOL_SHELL, &body, run)
}

/// Runs `shell` commands for real in the agent's Zone C, with the same build
/// directory and toolchains as `shell_cargo` and the same git settings as
/// `shell_git`.
#[derive(Debug)]
pub struct ZoneCShell(pub ZoneCCargo);

impl CommandConsole for ZoneCShell {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        self.0.run_program(SHELL_PROGRAM, args, GIT_ENV)
    }
}

#[cfg(test)]
#[path = "agent_shell_tests.rs"]
mod tests;
