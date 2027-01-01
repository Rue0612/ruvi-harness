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
/// `--mcp-config` and `--allowedTools`, so any change to it must be deliberate.
#[test]
fn driver_session_open_carries_the_mcp_field_exactly() {
    let bytes = serde_json::to_string(&open_request()).unwrap();
    assert_eq!(
        bytes,
        concat!(
            r#"{"taskId":"t-1","cwd":"/work/t-1","model":null,"#,
            r#""resumeSessionId":null,"capsuleContext":null,"#,
            r#""mcp_servers":[{"args":["mcp-bridge"],"#,
            r#""command":"/opt/ruvi/bin/ruvi-harnessd","name":"ruvi-harness","#,
            r#""non_edit_tools":["output_read","#,
            r#""shell_cargo","shell_git","allowed_command","request_access","verify","lsp_diagnostics","#,
            r#""chat_read","read_slice","read_symbol","repo_map","find_uses","#,
            r#""list_files","search_text","propose_team","ruvi_help","memory_search","memory_propose","propose_pull_request"]}]}"#
        )
    );
}

/// Verifies `harness_bridge` exposes all 19 non-edit tools from `AGENT_TOOLS`
/// and excludes file-editing tools.
#[test]
fn harness_bridge_lists_all_non_edit_tools_and_excludes_edits() {
    let server = McpServerSpec::harness_bridge(Path::new(TRAMPOLINE)).unwrap();
    assert_eq!(server.non_edit_tools.len(), 19);
    for expected in ["list_files", "search_text", "propose_team"] {
        assert!(
            server.non_edit_tools.iter().any(|tool| tool == expected),
            "missing non-edit tool {expected}"
        );
    }
    for edit in ["edit_slice", "edit_symbol", "create_file"] {
        assert!(
            !server.non_edit_tools.iter().any(|tool| tool == edit),
            "edit tool {edit} must not be in non_edit_tools"
        );
    }
}

/// Verifies `non_edit_tools` is omitted when empty for backward compatibility.
#[test]
fn empty_non_edit_tools_is_omitted() {
    let mut request = open_request();
    request.mcp_servers[0].non_edit_tools.clear();
    let value = serde_json::to_value(&request).unwrap();
    assert!(value["mcp_servers"][0].get("non_edit_tools").is_none());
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

/// Verifies a relative path yields no server, so an agent is never
/// told to run a command looked up through its own `PATH`.
#[test]
fn relative_own_program_gives_no_server() {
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
