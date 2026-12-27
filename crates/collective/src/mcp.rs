//! Minimal standalone MCP JSON-RPC handler stub for `collective`.
//!
//! Exposes read-only capsule inspection tools (`collective_list_capsules` and
//! `collective_read_capsule`) so external tools can connect over stdio without
//! pulling in any editor, daemon, or LLM SDK dependency.

use ruvi_plugin_sdk::jsonrpc::result_response;
use ruvi_plugin_sdk::mcp::{DispatchAction, McpConfig, McpDispatcher, ServerInfo};
pub use ruvi_plugin_sdk::protocol::{INTERNAL_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND};
use serde_json::{Value, json};

use crate::store::CollectiveStore;

/// MCP protocol revision advertised by this stub.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

const MCP_CONFIG: McpConfig<'static> = McpConfig {
    server: ServerInfo {
        name: "collective",
        version: env!("CARGO_PKG_VERSION"),
    },
    default_version: MCP_PROTOCOL_VERSION,
    supported_versions: &[MCP_PROTOCOL_VERSION],
    instructions: None,
    require_initialize: false,
};

/// Tool name: list stored task capsule identifiers.
pub const TOOL_LIST_CAPSULES: &str = "collective_list_capsules";
/// Tool name: read one stored [`crate::capsule::TaskCapsule`].
pub const TOOL_READ_CAPSULE: &str = "collective_read_capsule";

/// Synchronous MCP JSON-RPC dispatcher backed by a [`CollectiveStore`].
#[derive(Clone, Debug)]
pub struct McpHandler {
    store: CollectiveStore,
}

impl McpHandler {
    /// Creates a handler reading from `store`.
    #[must_use]
    pub fn new(store: CollectiveStore) -> Self {
        Self { store }
    }

    /// Handles one JSON-RPC request or notification. Returns `None` for
    /// notifications (messages without an `id`).
    #[must_use]
    pub fn handle(&self, message: &Value) -> Option<Value> {
        let mut dispatcher = McpDispatcher::new(MCP_CONFIG);
        match dispatcher.dispatch(message, tools_list, |_| Ok(())) {
            DispatchAction::Silent => None,
            DispatchAction::Reply(reply) => Some(reply),
            DispatchAction::ToolCall { id, params } => {
                Some(result_response(&id, self.call_tool(&params)))
            }
        }
    }

    fn call_tool(&self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| (INVALID_PARAMS, "tools/call requires `name`".to_owned()))?;
        let args = params.get("arguments").unwrap_or(&Value::Null);
        match name {
            TOOL_LIST_CAPSULES => {
                let ids = self
                    .store
                    .list_capsules()
                    .map_err(|e| (INTERNAL_ERROR, e.to_string()))?;
                Ok(tool_json_result(&json!({ "capsules": ids })))
            }
            TOOL_READ_CAPSULE => {
                let task_id = args.get("task_id").and_then(Value::as_str).ok_or_else(|| {
                    (
                        INVALID_PARAMS,
                        format!("{TOOL_READ_CAPSULE} requires string `task_id`"),
                    )
                })?;
                let capsule = self
                    .store
                    .load_capsule(task_id)
                    .map_err(|e| (INTERNAL_ERROR, e.to_string()))?;
                Ok(tool_json_result(&capsule))
            }
            _ => Err((METHOD_NOT_FOUND, format!("unknown tool `{name}`"))),
        }
    }
}

fn tools_list() -> Value {
    json!({
        "tools": [
            {
                "name": TOOL_LIST_CAPSULES,
                "description": "List stored TaskCapsule identifiers in the local collective data dir.",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": TOOL_READ_CAPSULE,
                "description": "Read a portable TaskCapsule by task_id.",
                "inputSchema": {
                    "type": "object",
                    "required": ["task_id"],
                    "properties": {
                        "task_id": { "type": "string" }
                    }
                }
            }
        ]
    })
}

fn tool_json_result<T: serde::Serialize>(value: &T) -> Value {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
    json!({
        "content": [{ "type": "text", "text": text }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capsule::TaskCapsule;

    #[test]
    fn initialize_list_and_read_capsule_over_mcp() {
        let tmp = tempfile::tempdir().unwrap();
        let store = CollectiveStore::new(tmp.path());
        store
            .save_capsule(&TaskCapsule::new("demo-1", "Test MCP").unwrap())
            .unwrap();
        let mcp = McpHandler::new(store);

        let init = mcp
            .handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }))
            .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "collective");

        let tools = mcp
            .handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
            .unwrap();
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 2);

        let read = mcp
            .handle(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": TOOL_READ_CAPSULE,
                    "arguments": { "task_id": "demo-1" }
                }
            }))
            .unwrap();
        let text = read["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Test MCP"), "{text}");

        assert!(
            mcp.handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .is_none()
        );
    }
}
