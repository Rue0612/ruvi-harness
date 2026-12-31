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
use std::sync::{Mutex, MutexGuard, PoisonError};

use collective::compact::cargo::compact_cargo_json;
use collective::compact::libtest::compact_test_output;
use collective::compact::stopped::{error_lines, misses_crate};
use ruvi_harness_sandbox::{
    CargoOutputKind, CargoShimDecision, ConsoleDecision, ConsolePolicyBroker, ConsoleRequest,
    ExecutionMode, MAX_ZONE_C_OUTPUT_BYTES, RunStop, classify_cargo,
};
use serde_json::{Value, json};

use crate::agent_test_record::TestRecord;
use crate::agent_zone_c::{
    CommandConsole, ConsoleRun, ShellAnswer, answer_with, plain_lines, string_args,
};

/// Tool name: run one `cargo` command.
pub const TOOL_SHELL_CARGO: &str = "shell_cargo";
/// Program name the console broker classifies.
const CARGO_PROGRAM: &str = "cargo";
/// Lines of plain output (`fmt --check`) shown before the handle line.
pub const MAX_PLAIN_LINES: usize = 40;
/// Exit code of tests that all passed.
const EXIT_OK: i32 = 0;
/// Refusal when the console broker does not allow a silent offline run.
pub const DENY_BROKER: &str =
    "this cargo command cannot run in the current mode; Plan mode allows only fmt --check";

/// The execution mode of the agent's current turn, read by its tools. It
/// starts as [`ExecutionMode::Plan`], so nothing builds before a turn says so.
#[derive(Debug)]
pub struct TurnMode(Mutex<(ExecutionMode, RunStop)>);

impl Default for TurnMode {
    fn default() -> Self {
        Self(Mutex::new((ExecutionMode::Plan, RunStop::default())))
    }
}

impl TurnMode {
    /// Sets the mode of the turn about to run.
    pub fn set(&self, mode: ExecutionMode) {
        self.lock().0 = mode;
    }

    fn lock(&self) -> MutexGuard<'_, (ExecutionMode, RunStop)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The current turn's mode.
    #[must_use]
    pub fn get(&self) -> ExecutionMode {
        self.lock().0
    }

    /// The current turn's mode, and what ends the programs that may not
    /// outlast the turn.
    #[must_use]
    pub fn turn(&self) -> (ExecutionMode, RunStop) {
        self.lock().clone()
    }

    /// Sets `mode` for one turn: when the guard drops, however the turn
    /// ended, the mode goes back to Plan, so tools called between turns
    /// never keep a Build turn's rights.
    #[must_use]
    pub fn for_turn(&self, mode: ExecutionMode) -> TurnModeGuard<'_> {
        *self.lock() = (mode, RunStop::default());
        TurnModeGuard(self)
    }
}

/// Puts a [`TurnMode`] back to Plan when the turn it was set for ends, and ends
/// the programs that the turn left open.
#[derive(Debug)]
pub struct TurnModeGuard<'a>(&'a TurnMode);

impl Drop for TurnModeGuard<'_> {
    fn drop(&mut self) {
        let mut turn = self.0.lock();
        turn.0 = ExecutionMode::Plan;
        turn.1.stop();
    }
}

/// One agent's `shell_cargo` tool.
#[derive(Debug)]
pub struct ShellCargo {
    console: Box<dyn CommandConsole>,
    worktree: PathBuf,
    mode: std::sync::Arc<TurnMode>,
    tests: Option<TestRecord>,
}

impl ShellCargo {
    /// The tool for the agent working in `worktree`, running through
    /// `console` and reading the turn's mode from `mode`.
    #[must_use]
    pub fn new(
        console: Box<dyn CommandConsole>,
        worktree: PathBuf,
        mode: std::sync::Arc<TurnMode>,
    ) -> Self {
        Self {
            console,
            worktree,
            mode,
            tests: None,
        }
    }

    /// Watches how the agent's tests end, so what passed runs once.
    #[must_use]
    pub fn with_test_record(mut self, tests: TestRecord) -> Self {
        self.tests = Some(tests);
        self
    }

    /// Classifies and runs `arguments` (`{ "args": [...] }`). Tests that
    /// passed for this agent on the files as they are now don't run again.
    ///
    /// # Errors
    /// A fixed refusal line, or why the run could not start.
    pub fn execute(&self, arguments: &Value) -> Result<ShellAnswer, String> {
        let requested = string_args(TOOL_SHELL_CARGO, arguments)?;
        let requested: Vec<&str> = requested.iter().map(String::as_str).collect();
        let (args, output) = self.allowed(&requested)?;
        let tests = self.tests.as_ref();
        let tests = tests.filter(|_| output == CargoOutputKind::TestText);
        let before = tests.and_then(TestRecord::files);
        let passed = tests
            .zip(before)
            .and_then(|(tests, now)| tests.passed(&args, now));
        if let Some(passed) = passed {
            return Ok(already_passed(passed));
        }
        let run = self.console.run(&args)?;
        if let Some(tests) = tests {
            tests.ran(&args, before, &run);
        }
        Ok(answer(&run, output))
    }

    /// Runs `requested` (without the leading `cargo`) when both policies
    /// allow it, and says how its output should be read.
    ///
    /// # Errors
    /// A fixed refusal line, or why the run could not start.
    pub fn run(&self, requested: &[&str]) -> Result<(ConsoleRun, CargoOutputKind), String> {
        let (args, output) = self.allowed(requested)?;
        Ok((self.console.run(&args)?, output))
    }

    /// The arguments to run for `requested`, when both policies allow it.
    fn allowed(&self, requested: &[&str]) -> Result<(Vec<String>, CargoOutputKind), String> {
        let (args, output) = match classify_cargo(requested) {
            CargoShimDecision::Run { args, output } => (args, output),
            CargoShimDecision::Deny { message } => return Err(message.to_owned()),
        };
        let request = ConsoleRequest {
            mode: self.mode.get(),
            program: CARGO_PROGRAM,
            args: &args,
            cwd: &self.worktree,
            worktree: &self.worktree,
        };
        if !matches!(
            ConsolePolicyBroker.evaluate(&request),
            ConsoleDecision::AllowOfflineSandbox { .. }
        ) {
            return Err(DENY_BROKER.to_owned());
        }
        Ok((args, output))
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_SHELL_CARGO,
        "description": "Run cargo check, test, clippy or fmt --check offline at the \
                        worktree root. Answers with a compact summary and a handle for \
                        output_read. Test only what you changed, by package or test \
                        name: the review of your work runs all the tests.",
        "inputSchema": {
            "type": "object",
            "required": ["args"],
            "properties": {
                "args": { "type": "array", "items": { "type": "string" } }
            }
        }
    })
}

/// What the agent reads when a crate is not on this computer.
pub(crate) const MISSING_CRATE: &str = "a crate is not downloaded, and commands have no internet: \
    the user can download the crates of the project's Cargo.lock with `cargo fetch`";

/// Whether Cargo stopped before it built anything, because a crate is not
/// on this computer.
pub(crate) fn stopped_without_crate(run: &ConsoleRun) -> bool {
    run.exit_code.is_some_and(|code| code != 0)
        && run.stdout.trim().is_empty()
        // The end of a longer one is cut, and that is where Cargo says why it
        // stopped.
        && run.stderr.len() < MAX_ZONE_C_OUTPUT_BYTES
        && misses_crate(&run.stderr)
}

/// `rendered`, then Cargo's own error when the run has no result.
fn with_reason(rendered: String, no_result: bool, run: &ConsoleRun) -> String {
    let mut lines = vec![rendered];
    if no_result && run.exit_code != Some(0) {
        lines.extend(error_lines(&run.stderr));
    }
    if stopped_without_crate(run) {
        lines.push(MISSING_CRATE.to_owned());
    }
    lines.join("\n")
}

/// The compact rendering for `output`, then how the run ended.
fn answer(run: &ConsoleRun, output: CargoOutputKind) -> ShellAnswer {
    let body = match output {
        CargoOutputKind::CompilerJson => {
            let report = compact_cargo_json(&run.stdout);
            with_reason(report.render(), report.success.is_none(), run)
        }
        CargoOutputKind::TestText => {
            let report = compact_test_output(&run.stdout);
            with_reason(report.render(), report.totals.is_none(), run)
        }
        CargoOutputKind::Plain => {
            plain_lines(&format!("{}\n{}", run.stdout, run.stderr), MAX_PLAIN_LINES)
        }
    };
    answer_with(CARGO_PROGRAM, &body, run)
}

/// The answer to tests that all passed on the same files, `passed` of them.
fn already_passed(passed: u64) -> ShellAnswer {
    let said = format!(
        "{passed} passed when you last ran this. No file that Git sees changed since, so \
         nothing ran again."
    );
    ShellAnswer {
        full: said.clone(),
        compact: said,
        exit_code: Some(EXIT_OK),
    }
}

#[cfg(test)]
#[path = "agent_shell_cargo_tests.rs"]
mod tests;
