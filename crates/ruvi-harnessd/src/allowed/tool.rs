//! The `allowed_command` tool: shows an agent the commands that the user
//! allowed in its project, and runs one of them in its Zone C.
//!
//! The agent only picks one by its exact text. A named file that changed
//! stops it, and the command gets the text that the user allowed, not what is
//! in the worktree by then. Plan mode has the tool too, and refuses
//! it (decision `0104`).

use std::fmt::{self, Debug, Formatter};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::team::Call;
use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, ExecutionMode, find_executable};
use serde_json::{Value, json};

use super::command::ExactCommand;
use super::request_tool::AskAccess;
use super::requests::{AccessRequests, Who};
use super::store::{Allowed, AllowedCommands};
use crate::agent_shell_cargo::TurnMode;
use crate::agent_shell_cargo_zone::cargo_env;
use crate::agent_zone_c::{
    CommandSetup, ConsoleRun, NOT_STARTED, ShellAnswer, ZoneCCommand, answer_with, first_lines,
};
use crate::quotas::LeaseKind;
use crate::shared::say;

/// Tool name: run one command that the user allowed.
pub const TOOL_ALLOWED_COMMAND: &str = "allowed_command";
/// What an agent hears of a command that stopped, whether the user is asked
/// about it or too much waits already.
const STOPPED: &str = "so it does not run. This is noted for the user. Don't wait for it: do \
    what you can without it, and say at the end what is left.";
/// The tool's one argument.
const COMMAND: &str = "command";
/// Lines of output shown before the handle line.
const MAX_LINES: usize = 60;
/// Refusal in Plan mode.
const PLAN_REFUSAL: &str = "these commands do not run in Plan mode";
/// Refusal of a text that isn't on the list.
const NOT_ALLOWED: &str =
    "the user did not allow this command; call without `command` for the exact texts";
/// The list, while it is empty.
const NOTHING: &str = "the user allowed no command yet";
/// Refusal of any other argument.
const BAD_ARGUMENTS: &str = "allowed_command takes only `command`, one exact text of its list";
/// Refusal while the list can't be read.
const NO_LIST: &str = "the allowed commands can't be read, so none runs";

/// Runs an allowed command.
pub trait CommandRunner: Send + Sync + Debug {
    /// Runs `command` at the worktree's root, with each path of `fixed`
    /// holding its text.
    ///
    /// # Errors
    /// A line for the agent when the run could not start.
    fn run(&self, command: &ExactCommand, fixed: &[(&str, &str)]) -> Result<ConsoleRun, String>;
}

/// Whose commands an agent may run, and where.
#[derive(Clone)]
pub struct AllowedIn {
    /// The lists of every project.
    pub store: AllowedCommands,
    /// What each agent may run once.
    pub requests: AccessRequests,
    /// The agent, and its project.
    pub who: Who,
    /// The agent's worktree.
    pub worktree: PathBuf,
    /// Where the question about a file that changed goes.
    pub asks: Arc<dyn AskAccess>,
}

impl Debug for AllowedIn {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("AllowedIn")
            .field("who", &self.who)
            .finish_non_exhaustive()
    }
}

/// What the tool answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AllowedAnswer {
    /// The commands, one on each line.
    List(String),
    /// The command ran.
    Ran(ShellAnswer),
}

/// One agent's `allowed_command` tool.
#[derive(Debug)]
pub struct AllowedCommandTool {
    project: AllowedIn,
    runner: Box<dyn CommandRunner>,
    mode: Arc<TurnMode>,
}

impl AllowedCommandTool {
    /// The tool for the commands of `project`, run through `runner` only
    /// while `mode` is Build.
    #[must_use]
    pub fn new(project: AllowedIn, runner: Box<dyn CommandRunner>, mode: Arc<TurnMode>) -> Self {
        Self {
            project,
            runner,
            mode,
        }
    }

    /// Runs the command of `arguments`, or lists all without one.
    ///
    /// # Errors
    /// A line for the agent: why nothing ran.
    pub fn execute(&self, arguments: &Value) -> Result<AllowedAnswer, String> {
        if self.mode.get() != ExecutionMode::Build {
            return Err(PLAN_REFUSAL.to_owned());
        }
        let asked = asked_command(arguments)?;
        let list = self.list()?;
        let AllowedIn { requests, who, .. } = &self.project;
        let once = requests.once(who);
        let Some(asked) = asked else {
            return Ok(AllowedAnswer::List(self.lines(&list, &once)));
        };
        let is_it = |allowed: &&Allowed| allowed.command().text() == asked;
        let (always, only_once) = (list.iter().find(is_it), once.iter().find(is_it));
        let both = || always.into_iter().chain(only_once);
        let first = both().next().ok_or(NOT_ALLOWED)?;
        // The user may have allowed the changed file for one run.
        let Some(allowed) = both().find(|allowed| self.changed(allowed).is_none()) else {
            let changed = self.changed(first).unwrap_or_default();
            if always.is_some() {
                self.project.asks.ask(Call::changed(asked));
            }
            return Err(format!(
                "`{changed}` changed since the user allowed `{asked}`, {STOPPED}"
            ));
        };
        // Used up before it runs, so two calls at once don't share it.
        let is_always = always.is_some_and(|always| std::ptr::eq(always, allowed));
        let used = (!is_always).then(|| requests.use_once(who, asked));
        let allowed = match &used {
            None => allowed,
            Some(once) => once.as_ref().ok_or(NOT_ALLOWED)?,
        };
        let command = allowed.command();
        let run = self.runner.run(command, &allowed.texts())?;
        let body = first_lines(&run, MAX_LINES);
        Ok(AllowedAnswer::Ran(answer_with(
            command.program(),
            &body,
            &run,
        )))
    }

    fn list(&self) -> Result<Vec<Allowed>, String> {
        self.project
            .store
            .list(&self.project.who.root)
            .map_err(|err| {
                say(format_args!("{err}"));
                NO_LIST.to_owned()
            })
    }

    /// What the agent may run, one on each line.
    fn lines(&self, always: &[Allowed], once: &[Allowed]) -> String {
        let in_both = |one: &Allowed, others: &[Allowed]| {
            let text = one.command().text();
            others.iter().any(|other| other.command().text() == text)
        };
        // Of a command in both lists, the line is of the one that runs.
        let stopped = |one: &Allowed| self.changed(one).is_some();
        let always_runs = |one: &&Allowed| !stopped(one) || !in_both(one, once);
        let always: Vec<Allowed> = always.iter().filter(always_runs).cloned().collect();
        let once = once.iter().filter(|one| !in_both(one, &always));
        let once = once.map(|once| format!("{} [once]", self.line(once)));
        let always = always.iter().map(|allowed| self.line(allowed));
        let lines: Vec<String> = always.chain(once).collect();
        if lines.is_empty() {
            return NOTHING.to_owned();
        }
        lines.join("\n")
    }

    /// The first file that stops `allowed` in the agent's worktree.
    fn changed(&self, allowed: &Allowed) -> Option<String> {
        let changed = allowed.changed_in(&self.project.worktree);
        changed.first().map(|path| (*path).to_owned())
    }

    fn line(&self, allowed: &Allowed) -> String {
        let text = allowed.command().text();
        match self.changed(allowed) {
            Some(changed) => format!("{text} [does not run: `{changed}` changed]"),
            None => text.to_owned(),
        }
    }
}

/// The text of `command`, if there is one.
fn asked_command(arguments: &Value) -> Result<Option<&str>, String> {
    let bad = || BAD_ARGUMENTS.to_owned();
    if arguments.is_null() {
        return Ok(None);
    }
    let arguments = arguments.as_object().ok_or_else(bad)?;
    if arguments.keys().any(|key| key != COMMAND) {
        return Err(bad());
    }
    arguments
        .get(COMMAND)
        .map(|command| command.as_str().ok_or_else(bad))
        .transpose()
}

/// The tool's `tools/list` entry. It doesn't depend on the list, so a new
/// command changes nothing in what an agent was told before.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_ALLOWED_COMMAND,
        "description": "Run a command that the user allowed in this project, at the worktree \
            root, with no network. Without `command`, lists them. `command` is the exact text \
            of one; nothing can be added. Answers with the first lines and a handle for \
            output_read.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                COMMAND: { "type": "string" }
            }
        }
    })
}

/// Runs allowed commands for real in the agent's Zone C. They get the rights
/// of a command that only edits files: no program of its own in `/tmp`, no
/// socket and no loopback (decision `0088`).
#[derive(Debug)]
pub struct ZoneCAllowed {
    /// The agent's Zone C.
    pub zone: Arc<ZoneCCommand>,
    /// Home whose `.cargo` and `.rustup` they may read.
    pub home: Option<PathBuf>,
}

impl ZoneCAllowed {
    /// The file to run. A name is looked up here and not in the sandbox,
    /// where a relative directory in `PATH` would be the agent's.
    fn program(&self, command: &ExactCommand) -> Option<PathBuf> {
        command.project_program().map_or_else(
            || find_executable(command.program(), self.zone.path_var.as_deref()),
            |path| Some(self.zone.worktree.join(path)),
        )
    }
}

impl CommandRunner for ZoneCAllowed {
    fn run(&self, command: &ExactCommand, fixed: &[(&str, &str)]) -> Result<ConsoleRun, String> {
        let not_started = |why| format!("{}{NOT_STARTED}{why}", command.program());
        let program = self.program(command);
        let program = program.ok_or_else(|| not_started("it is not installed"))?;
        let program = program.to_str();
        let home = self.home.as_deref().map(Path::to_string_lossy);
        let setup = CommandSetup {
            program: program.ok_or_else(|| not_started("its path is not UTF-8"))?,
            target_dir: None,
            home: self.home.as_deref(),
            fixed,
            env: &cargo_env(home.as_deref(), false),
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            place: LeaseKind::Command,
        };
        self.zone.run(&setup, command.args())
    }
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
