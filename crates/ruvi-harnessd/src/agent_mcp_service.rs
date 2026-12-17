//! What an agent may do over its MCP socket, and who is asking.
//!
//! The caller is fixed by the socket the request arrived on (one socket per
//! agent, harness memory design §6), never by the request: fields such as
//! `agent_id` or `trust` in a message are plain data the service ignores.

use collective::mcp::{INVALID_PARAMS, METHOD_NOT_FOUND, McpHandler, TOOL_READ_CAPSULE};
use serde_json::{Value, json};

/// JSON-RPC version string.
const JSONRPC_VERSION: &str = "2.0";
/// The MCP method listing tools.
const TOOLS_LIST: &str = "tools/list";
/// The MCP method calling a tool.
const TOOLS_CALL: &str = "tools/call";
/// Tools an agent may see and call: an allowlist, so a tool added to
/// [`McpHandler`] stays hidden from agents until it is reviewed for them.
pub const AGENT_TOOLS: &[&str] = &[TOOL_READ_CAPSULE];

/// The agent behind an MCP connection, taken from the socket it connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpCaller {
    agent_id: String,
}

impl McpCaller {
    /// The caller served on `agent_id`'s own socket.
    #[must_use]
    pub fn new(agent_id: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
        }
    }

    /// The agent id (its worktree and task id).
    #[must_use]
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }
}

/// Answers one MCP JSON-RPC message for `caller`; `None` for notifications.
pub trait AgentToolService: Send + Sync {
    /// Handles `message` sent by `caller`.
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value>;
}

/// [`McpHandler`] narrowed to what one agent may do: only [`AGENT_TOOLS`], and
/// only its own task capsule.
#[derive(Clone, Debug)]
pub struct AgentCapsuleTools {
    handler: McpHandler,
}

impl AgentCapsuleTools {
    /// Serves `handler`'s tools, narrowed per caller.
    #[must_use]
    pub const fn new(handler: McpHandler) -> Self {
        Self { handler }
    }
}

impl AgentToolService for AgentCapsuleTools {
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value> {
        let id = message.get("id")?;
        match message.get("method").and_then(Value::as_str) {
            Some(TOOLS_LIST) => {
                let mut response = self.handler.handle(message)?;
                if let Some(tools) = response
                    .pointer_mut("/result/tools")
                    .and_then(Value::as_array_mut)
                {
                    tools.retain(|tool| tool["name"].as_str().is_some_and(is_agent_tool));
                }
                Some(response)
            }
            Some(TOOLS_CALL) => match check_call(caller, message) {
                Ok(()) => self.handler.handle(message),
                Err((code, text)) => Some(error_response(id, code, &text)),
            },
            _ => self.handler.handle(message),
        }
    }
}

fn is_agent_tool(name: &str) -> bool {
    AGENT_TOOLS.contains(&name)
}

/// Refuses a tool outside [`AGENT_TOOLS`] and another task's capsule.
fn check_call(caller: &McpCaller, message: &Value) -> Result<(), (i64, String)> {
    let params = message.get("params").unwrap_or(&Value::Null);
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    if !is_agent_tool(name) {
        return Err((METHOD_NOT_FOUND, format!("unknown tool `{name}`")));
    }
    let task = params.pointer("/arguments/task_id").and_then(Value::as_str);
    if name == TOOL_READ_CAPSULE && task != Some(caller.agent_id()) {
        return Err((
            INVALID_PARAMS,
            "an agent may read only its own task capsule".to_owned(),
        ));
    }
    Ok(())
}

fn error_response(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "error": { "code": code, "message": message }
    })
}
