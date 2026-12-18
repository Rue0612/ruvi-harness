//! The `shell_cargo` tool: runs an agent's `cargo` command offline in Zone C
//! and answers with the compact rendering, keeping the full text for
//! `output_read` (command shims design §2–§3).
//!
//! Two policies must both allow a command: the shim's
//! [`classify_cargo`] (what cargo may do at all) and the console broker's
//! Tier 1 rule for the turn's execution mode (Plan mode never builds). A
//! command either policy refuses never runs; the agent reads one fixed line.

use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use collective::compact::cargo::compact_cargo_json;
use collective::compact::clean_line;
use collective::compact::libtest::compact_test_output;
use ruvi_harness_sandbox::{
    CargoOutputKind, CargoShimDecision, ConsoleDecision, ConsolePolicyBroker, ConsoleRequest,
    ExecutionMode, classify_cargo,
};
use serde_json::{Value, json};

/// Tool name: run one `cargo` command.
pub const TOOL_SHELL_CARGO: &str = "shell_cargo";
/// Program name the console broker classifies.
const CARGO_PROGRAM: &str = "cargo";
/// Lines of plain output (`fmt --check`) shown before the handle line.
pub const MAX_PLAIN_LINES: usize = 40;
/// Refusal when the console broker does not allow a silent offline run.
pub const DENY_BROKER: &str =
    "this cargo command cannot run in the current mode; Plan mode allows only fmt --check";

/// The execution mode of the agent's current turn, read by its tools. It
/// starts as [`ExecutionMode::Plan`], so nothing builds before a turn says so.
#[derive(Debug)]
pub struct TurnMode(Mutex<ExecutionMode>);

impl Default for TurnMode {
    fn default() -> Self {
        Self(Mutex::new(ExecutionMode::Plan))
    }
}

impl TurnMode {
    /// Sets the mode of the turn about to run.
    pub fn set(&self, mode: ExecutionMode) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = mode;
    }

    /// The current turn's mode.
    #[must_use]
    pub fn get(&self) -> ExecutionMode {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What one Zone C `cargo` run produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CargoRun {
    /// Exit code, or `None` when killed by a signal or the timeout.
    pub exit_code: Option<i32>,
    /// Standard output, lossily decoded.
    pub stdout: String,
    /// Standard error, lossily decoded.
    pub stderr: String,
    /// The run hit its wall-clock timeout.
    pub timed_out: bool,
}

/// Runs `cargo` with exactly the given arguments in the agent's Zone C.
pub trait CargoConsole: Send + Sync + Debug {
    /// Runs `cargo <args>` at the worktree root; `Err` is a line for the agent.
    ///
    /// # Errors
    /// When the run could not start (quota, sandbox).
    fn run(&self, args: &[String]) -> Result<CargoRun, String>;
}

/// The compact answer and the full text it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CargoAnswer {
    /// What the agent reads first.
    pub compact: String,
    /// Everything cargo wrote, for `output_read`.
    pub full: String,
}

/// One agent's `shell_cargo` tool.
#[derive(Debug)]
pub struct ShellCargo {
    console: Box<dyn CargoConsole>,
    worktree: PathBuf,
    mode: std::sync::Arc<TurnMode>,
}

impl ShellCargo {
    /// The tool for the agent working in `worktree`, running through
    /// `console` and reading the turn's mode from `mode`.
    #[must_use]
    pub fn new(
        console: Box<dyn CargoConsole>,
        worktree: PathBuf,
        mode: std::sync::Arc<TurnMode>,
    ) -> Self {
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
    pub fn execute(&self, arguments: &Value) -> Result<CargoAnswer, String> {
        let requested = string_args(arguments)?;
        let requested: Vec<&str> = requested.iter().map(String::as_str).collect();
        let (args, output) = match classify_cargo(&requested) {
            CargoShimDecision::Run { args, output } => (args, output),
            CargoShimDecision::Deny { message } => return Err(message.to_owned()),
        };
        let request = ConsoleRequest {
            mode: self.mode.get(),
            program: CARGO_PROGRAM,
            args: &args,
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
        let run = self.console.run(&args)?;
        Ok(answer(&run, output))
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_SHELL_CARGO,
        "description": "Run cargo check, test, clippy or fmt --check offline at the \
                        worktree root. Answers with a compact summary and a handle for \
                        output_read.",
        "inputSchema": {
            "type": "object",
            "required": ["args"],
            "properties": {
                "args": { "type": "array", "items": { "type": "string" } }
            }
        }
    })
}

/// `args` as strings, or the line the agent reads.
fn string_args(arguments: &Value) -> Result<Vec<String>, String> {
    arguments
        .get("args")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        })
        .ok_or_else(|| format!("{TOOL_SHELL_CARGO} requires `args`, an array of strings"))
}

/// The compact rendering for `output`, then how the run ended.
fn answer(run: &CargoRun, output: CargoOutputKind) -> CargoAnswer {
    let body = match output {
        CargoOutputKind::CompilerJson => compact_cargo_json(&run.stdout).render(),
        CargoOutputKind::TestText => compact_test_output(&run.stdout).render(),
        CargoOutputKind::Plain => plain_lines(&format!("{}\n{}", run.stdout, run.stderr)),
    };
    let status = if run.timed_out {
        "cargo was stopped at its time limit".to_owned()
    } else {
        run.exit_code.map_or_else(
            || "cargo was killed by a signal".to_owned(),
            |code| format!("cargo exited with status {code}"),
        )
    };
    let separator = if body.is_empty() { "" } else { "\n" };
    CargoAnswer {
        compact: format!("{body}{separator}{status}"),
        full: format!("{}{}", run.stdout, run.stderr),
    }
}

/// The first non-empty lines of plain output, cleaned and capped.
fn plain_lines(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .take(MAX_PLAIN_LINES)
        .map(clean_line)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[path = "agent_shell_cargo_tests.rs"]
mod tests;
