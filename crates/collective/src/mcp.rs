//! Minimal standalone MCP JSON-RPC handler stub for `collective`.
//!
//! Exposes read-only capsule inspection tools (`collective_list_capsules` and
//! `collective_read_capsule`) so external tools can connect over stdio without
//! pulling in any editor, daemon, or LLM SDK dependency.

use serde_json::{Value, json};

use crate::store::CollectiveStore;

/// JSON-RPC version string.
const JSONRPC_VERSION: &str = "2.0";
/// MCP protocol revision advertised by this stub.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
/// JSON-RPC error code: method not found.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC error code: invalid params.
pub const INVALID_PARAMS: i64 = -32602;
/// JSON-RPC error code: internal error.
pub const INTERNAL_ERROR: i64 = -32603;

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
        let id = message.get("id")?;
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Some(error_response(id, INVALID_PARAMS, "missing method"));
        };
        let params = message.get("params").unwrap_or(&Value::Null);
        let outcome = match method {
            "initialize" => Ok(json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "collective",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tools_list()),
            "tools/call" => self.call_tool(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        };
        Some(match outcome {
            Ok(result) => json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": result }),
            Err((code, msg)) => error_response(id, code, &msg),
        })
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

fn error_response(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "error": { "code": code, "message": message }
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
