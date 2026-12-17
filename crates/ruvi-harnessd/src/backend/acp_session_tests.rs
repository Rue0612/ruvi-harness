use std::path::{Path, PathBuf};

use serde_json::json;

use super::new_session_params;
use crate::backend::SessionOpenRequest;
use crate::backend::mcp_server::McpServerSpec;

const TRAMPOLINE: &str = "/opt/ruvi/bin/ruvi-harnessd";

fn request(mcp_servers: Vec<McpServerSpec>) -> SessionOpenRequest {
    SessionOpenRequest {
        task_id: "t-1".to_owned(),
        cwd: PathBuf::from("/work/t-1"),
        model: None,
        resume_session_id: None,
        capsule_context: None,
        mcp_servers,
    }
}

/// Verifies `session/new` carries exactly one stdio MCP server, the harness
/// bridge, with the command and arguments ACP agents will run: this is what
/// makes ACP agents see the per-agent MCP socket.
#[test]
fn session_new_carries_exactly_the_harness_bridge() {
    let bridge = McpServerSpec::harness_bridge(Path::new(TRAMPOLINE)).unwrap();
    let params = new_session_params(&request(vec![bridge])).unwrap();
    assert_eq!(
        params["mcpServers"],
        json!([{
            "name": "ruvi-harness",
            "command": TRAMPOLINE,
            "args": ["mcp-bridge"],
            "env": []
        }])
    );
    assert_eq!(params["cwd"], "/work/t-1");
}

/// Verifies an agent given no server is told about none, so a fail-closed
/// launch without MCP sends an empty list rather than a stale entry.
#[test]
fn session_new_without_servers_sends_an_empty_list() {
    let params = new_session_params(&request(Vec::new())).unwrap();
    assert_eq!(params["mcpServers"], json!([]));
}
