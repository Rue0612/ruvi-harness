use std::path::{Path, PathBuf};

use super::McpServerSpec;
use crate::backend::SessionOpenRequest;

const TRAMPOLINE: &str = "/opt/ruvi/bin/ruvi-harnessd";

fn open_request() -> SessionOpenRequest {
    SessionOpenRequest {
        task_id: "t-1".to_owned(),
        cwd: PathBuf::from("/work/t-1"),
        model: None,
        resume_session_id: None,
        capsule_context: None,
        mcp_servers: McpServerSpec::harness_bridge(Path::new(TRAMPOLINE))
            .into_iter()
            .collect(),
    }
}

/// Verifies the exact `driver/session_open` bytes, MCP field included: this
/// is the wire contract out-of-tree drivers (`ruvi-claude`) read to build
/// `--mcp-config`, so any change to it must be deliberate.
#[test]
fn driver_session_open_carries_the_mcp_field_exactly() {
    let bytes = serde_json::to_string(&open_request()).unwrap();
    assert_eq!(
        bytes,
        concat!(
            r#"{"task_id":"t-1","cwd":"/work/t-1","model":null,"#,
            r#""resume_session_id":null,"capsule_context":null,"#,
            r#""mcp_servers":[{"args":["mcp-bridge"],"#,
            r#""command":"/opt/ruvi/bin/ruvi-harnessd","name":"ruvi-harness"}]}"#
        )
    );
}

/// Verifies the config is byte-identical across two independent builds, so
/// what the agent sees does not change its prompt prefix between sessions
/// (memory design §7: stable injected bytes).
#[test]
fn mcp_config_bytes_are_stable() {
    let first = serde_json::to_vec(&open_request()).unwrap();
    let second = serde_json::to_vec(&open_request()).unwrap();
    assert_eq!(first, second);
}

/// Verifies a relative trampoline yields no server, so an agent is never
/// told to run a command looked up through its own `PATH`.
#[test]
fn relative_trampoline_gives_no_server() {
    assert_eq!(
        McpServerSpec::harness_bridge(Path::new("ruvi-harnessd")),
        None
    );
}

/// Verifies drivers that know nothing of MCP see the same `session_open` as
/// before: an empty list is omitted, not sent as `[]`.
#[test]
fn empty_mcp_list_is_omitted() {
    let mut request = open_request();
    request.mcp_servers.clear();
    let value = serde_json::to_value(&request).unwrap();
    assert!(value.get("mcp_servers").is_none());
}
