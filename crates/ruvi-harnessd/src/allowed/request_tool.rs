//! The `request_access` tool: an agent says what it can't do with what it
//! has (decision `0102`).
//!
//! Its words are only shown to the user, who writes the command. The answer
//! is always the same, so it tells nothing about what the user allows, saw
//! or refused.

use std::sync::Arc;

use collective::team::Call;
pub use collective::team::TOOL_REQUEST_ACCESS;
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use crate::agent_mcp_service::{AgentToolService, McpCaller, TOOLS_CALL, TOOLS_LIST};
use crate::agent_output_read::{tool_error, tool_text};
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::hidden_chars::show_hidden;

/// The tool's one argument.
const WHY: &str = "why";
/// Longest reason, in characters, once its hidden ones are visible. The user
/// reads all of it.
pub const MAX_WHY: usize = 300;
/// The answer to every request.
const NOTED: &str = "Request noted. Don't wait for it: do what you can without it, and say at \
    the end what is left.";
/// Refusal in Plan mode.
const PLAN_REFUSAL: &str = "there is nothing to ask for in Plan mode";
/// Refusal of any other argument.
const BAD_ARGUMENTS: &str = "request_access takes only `why`, a text";

/// Where the requests of one agent go.
pub trait AskAccess: Send + Sync {
    /// Keeps `call` for the user, unless too much waits already. The agent
    /// isn't told which.
    fn ask(&self, call: Call);
}

/// Checks the arguments of one call and passes the request on.
///
/// # Errors
/// What is wrong with the call itself, for the agent.
fn request(asks: &dyn AskAccess, mode: ExecutionMode, arguments: &Value) -> Result<(), String> {
    if mode != ExecutionMode::Build {
        return Err(PLAN_REFUSAL.to_owned());
    }
    let only = arguments.as_object().filter(|map| map.len() == 1);
    let why = only.and_then(|map| map.get(WHY)).and_then(Value::as_str);
    // On one line, so no part of it can look like the harness's own words.
    let words: Vec<&str> = why.ok_or(BAD_ARGUMENTS)?.split_whitespace().collect();
    let why = show_hidden(&words.join(" "));
    if why.is_empty() {
        return Err(BAD_ARGUMENTS.to_owned());
    }
    if why.chars().count() > MAX_WHY {
        return Err(format!("`why` can have {MAX_WHY} characters"));
    }
    asks.ask(Call::access(&why));
    Ok(())
}

/// An agent's tools, with `request_access`.
pub struct WithRequests {
    tools: Arc<dyn AgentToolService>,
    asks: Box<dyn AskAccess>,
    mode: Arc<TurnMode>,
    stats: Arc<AgentStats>,
}

impl WithRequests {
    /// `tools`, with the requests that `asks` takes while `mode` is Build.
    #[must_use]
    pub fn new(
        tools: Arc<dyn AgentToolService>,
        asks: Box<dyn AskAccess>,
        mode: Arc<TurnMode>,
        stats: Arc<AgentStats>,
    ) -> Self {
        Self {
            tools,
            asks,
            mode,
            stats,
        }
    }
}

impl AgentToolService for WithRequests {
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value> {
        if message["method"] == TOOLS_LIST {
            let mut answer = self.tools.handle(caller, message)?;
            if let Some(tools) = answer
                .pointer_mut("/result/tools")
                .and_then(Value::as_array_mut)
            {
                tools.push(definition());
            }
            return Some(answer);
        }
        let its =
            message["method"] == TOOLS_CALL && message["params"]["name"] == TOOL_REQUEST_ACCESS;
        if !its {
            return self.tools.handle(caller, message);
        }
        let id = message.get("id")?;
        let arguments = &message["params"]["arguments"];
        let result = match request(&*self.asks, self.mode.get(), arguments) {
            Ok(()) => tool_text(NOTED),
            Err(line) => tool_error(&line),
        };
        self.stats
            .record_call(TOOL_REQUEST_ACCESS, arguments, &result);
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_REQUEST_ACCESS,
        "description": "Ask the user for a command when your task needs one and no tool does it. \
            Say what you want to do and why, in a sentence; the user decides what runs. The \
            answer is always the same. Don't wait or ask again: do what you can, and say at the \
            end what is left. What the user allows is in `allowed_command`.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": [WHY],
            "properties": {
                WHY: { "type": "string", "maxLength": MAX_WHY }
            }
        }
    })
}

#[cfg(test)]
#[path = "request_tool_tests.rs"]
mod tests;
