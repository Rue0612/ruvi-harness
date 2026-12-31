//! Tools that the user adds for agents (decision `0114`): programs from
//! outside, each in a sandbox of its own, which speak MCP ([`mcp`]).
//!
//! A program starts at an agent's first call and stays open for the next ones
//! ([`session`]), so a tool can keep something running between them. It ends
//! with the turn, with the agent, or when it is not used for a while.

pub mod mcp;
pub mod picture;
pub mod session;

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::sync::{Arc, Mutex, PoisonError};

use ruvi_harness_sandbox::{
    DEFAULT_CONSOLE_TIMEOUT, ExecutionMode, LongRun, RunStop, ZoneTool, look_dirs,
};
use serde_json::Value;

use self::mcp::ToolAnswer;
use self::picture::Picture;
use self::session::Session;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_zone_c::CommandSetup;
use crate::config_tools::{InstalledTool, ToolRight};
use crate::quotas::LeaseKind;

/// Starts the program of a tool.
pub trait ToolRunner: Send + Sync + Debug {
    /// Starts `tool`, which `stop` ends.
    ///
    /// # Errors
    /// A line for the agent when it could not start.
    fn open(&self, tool: &InstalledTool, stop: RunStop) -> Result<LongRun, String>;

    /// Lets `tool` draw `input`.
    ///
    /// # Errors
    /// Why there is no picture.
    fn draw(&self, tool: &InstalledTool, input: &str, stop: &RunStop) -> Result<Picture, String>;
}

/// One agent's added tools.
#[derive(Debug)]
pub struct ToolPlugins {
    tools: Vec<InstalledTool>,
    runner: Box<dyn ToolRunner>,
    mode: Arc<TurnMode>,
    /// The open programs, by the tool's name.
    open: Mutex<BTreeMap<String, Arc<Session>>>,
}

impl ToolPlugins {
    /// `tools`, started through `runner` only while `mode` is Build.
    #[must_use]
    pub fn new(
        tools: Vec<InstalledTool>,
        runner: Box<dyn ToolRunner>,
        mode: Arc<TurnMode>,
    ) -> Self {
        Self {
            tools,
            runner,
            mode,
            open: Mutex::default(),
        }
    }

    /// The `tools/list` entries, in Plan and Build turns alike (decision
    /// `0104`).
    pub fn definitions(&self) -> impl Iterator<Item = Value> + '_ {
        self.tools.iter().map(|tool| tool.definition.clone())
    }

    /// Whether `name` is one of the tools.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.tools.iter().any(|tool| tool.name == name)
    }

    /// Calls the tool `name`, or `None` when there is none.
    ///
    /// # Errors
    /// A line for the agent: why there is no answer.
    pub fn call(&self, name: &str, arguments: &Value) -> Option<Result<ToolAnswer, String>> {
        let tool = self.tools.iter().find(|tool| tool.name == name)?;
        Some(self.call_tool(tool, arguments))
    }

    fn call_tool(&self, tool: &InstalledTool, arguments: &Value) -> Result<ToolAnswer, String> {
        let name = &tool.name;
        let (mode, turn_ends) = self.mode.turn();
        if mode != ExecutionMode::Build {
            return Err(format!("{name} does not run in Plan mode"));
        }
        let session = self.session(tool, turn_ends.clone())?;
        let answer = session
            .call(name, arguments, DEFAULT_CONSOLE_TIMEOUT, tool.idle)
            .map_err(|why| {
                format!("{name} gave no answer: {why}. What it had open is gone; the next call starts it again")
            })?;
        Ok(self.with_picture(tool, answer, &turn_ends))
    }

    /// The open program of `tool`, started if there is none.
    fn session(&self, tool: &InstalledTool, turn_ends: RunStop) -> Result<Arc<Session>, String> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(session) = open.get(&tool.name).filter(|session| !session.is_ended()) {
            return Ok(Arc::clone(session));
        }
        // Gone before the next one starts, with the console lease it held.
        open.remove(&tool.name);
        let session = Arc::new(Session::new(self.runner.open(tool, turn_ends)?));
        open.insert(tool.name.clone(), Arc::clone(&session));
        Ok(session)
    }
}

/// Runs tools for real in the agent's Zone C.
#[derive(Clone, Debug)]
pub struct ZoneCTools(pub ZoneCCargo);

impl ToolRunner for ZoneCTools {
    fn open(&self, tool: &InstalledTool, stop: RunStop) -> Result<LongRun, String> {
        let cargo = &self.0;
        let runs_project = tool.has(ToolRight::RunProject);
        let setup = CommandSetup {
            program: &tool.name,
            target_dir: runs_project.then_some(cargo.target_dir.as_path()),
            // It builds nothing, so it sees no toolchain.
            home: None,
            fixed: &[],
            env: &[],
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            place: LeaseKind::Tool,
        };
        let program = ZoneTool {
            program: &tool.program,
            terminals: tool.has(ToolRight::Terminal),
        };
        cargo.zone.open(&setup, &program, stop)
    }

    fn draw(&self, tool: &InstalledTool, input: &str, stop: &RunStop) -> Result<Picture, String> {
        let ZoneCCargo { zone, home, .. } = &self.0;
        let home = home.as_deref();
        let run = zone.draw(&tool.program, home, input, stop)?;
        Ok(Picture {
            png: picture::png_of(&run)?,
            has_look: home.is_some_and(|home| !look_dirs(home).is_empty()),
        })
    }
}

#[cfg(test)]
mod tests;
