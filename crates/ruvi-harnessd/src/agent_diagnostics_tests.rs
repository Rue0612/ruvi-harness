//! Tests for the `lsp_diagnostics` tool and its per-agent store.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

const WORKTREE: &str = "/data/agents/claude-1";

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

fn store() -> EditorDiagnostics {
    EditorDiagnostics::new(PathBuf::from(WORKTREE))
}

fn editor_answer() -> Value {
    json!([
        { "buffer": 1, "path": "/data/agents/claude-1/src/lib.rs", "line": 1, "col": 0,
          "endLine": 1, "endCol": 3, "severity": "error", "message": "in worktree" },
        { "buffer": 2, "path": "/data/agents/claude-1/tests/t.rs", "line": 0, "col": 0,
          "endLine": 0, "endCol": 3, "severity": "warning", "message": "test file" },
        { "buffer": 3, "path": "/home/rue/project/src/lib.rs", "line": 1, "col": 0,
          "endLine": 1, "endCol": 3, "severity": "error", "message": "user checkout" },
    ])
}

/// The definition is what agents see in `tools/list`: its name must match
/// the allowlisted one, and `path` is optional so a bare call lists all.
#[test]
fn definition_names_the_tool() {
    let def = definition();
    assert_eq!(def["name"], TOOL_LSP_DIAGNOSTICS);
    assert!(def["inputSchema"].get("required").is_none());
}

/// Before any prompt carried diagnostics the tool says so plainly, instead
/// of an empty list that would read as "no problems".
#[test]
fn says_when_there_is_no_snapshot() {
    let result = store().call(&json!({}));
    assert_eq!(text(&result), NO_SNAPSHOT);
    assert!(result.get("isError").is_none());
}

/// A prompt's diagnostics are served for the worktree only, and a later
/// prompt without them clears them, so stale diagnostics never pass for
/// current ones.
#[test]
fn serves_the_worktree_part_and_clears_on_a_bare_prompt() {
    let store = store();
    store.replace(Some(&editor_answer()));
    let all = store.call(&Value::Null);
    assert!(text(&all).contains("src/lib.rs:2:1: error: in worktree"));
    assert!(!text(&all).contains("user checkout"));
    store.replace(None);
    assert_eq!(text(&store.call(&json!({}))), NO_SNAPSHOT);
}

/// The `path` filter keeps one directory; a path that is absolute or climbs
/// with `..` is refused as a tool error, since the agent addresses files
/// relative to its worktree only.
#[test]
fn filters_by_relative_path_and_refuses_others() {
    let store = store();
    store.replace(Some(&editor_answer()));
    let tests = text(&store.call(&json!({ "path": "./tests" }))).to_owned();
    assert!(tests.contains("tests/t.rs") && !tests.contains("src/lib.rs"));
    for bad in [
        json!({ "path": "/etc" }),
        json!({ "path": "../x" }),
        json!({ "path": 3 }),
    ] {
        assert_eq!(store.call(&bad)["isError"], true, "{bad}");
    }
}
