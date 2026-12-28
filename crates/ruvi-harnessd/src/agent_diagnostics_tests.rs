//! Tests for the `lsp_diagnostics` tool and its per-agent store.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

const WORKTREE: &str = "/data/agents/claude-1";

/// The compact answer to `arguments`.
fn compact(store: &EditorDiagnostics, arguments: &Value) -> String {
    store.answer(arguments).unwrap().compact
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
    let answer = store().answer(&json!({})).unwrap();
    assert_eq!(
        answer.compact,
        format!("{NO_LANGUAGE_SERVER}\n{NO_SNAPSHOT}")
    );
    assert_eq!(answer.full, None);
}

/// No language server runs in a worktree, so an agent must not read an empty
/// list as clean code: the description and every answer say so and name the
/// way to check.
#[test]
fn warns_that_an_empty_list_proves_nothing() {
    let description = definition()["description"].as_str().unwrap().to_owned();
    assert!(description.contains(NO_LANGUAGE_SERVER));
    let store = store();
    store.replace(Some(&json!([])));
    for arguments in [json!({}), json!({ "path": "src" })] {
        let answer = compact(&store, &arguments);
        assert!(answer.starts_with(NO_LANGUAGE_SERVER), "{answer}");
        assert!(answer.contains("0 errors"), "{answer}");
    }
    assert!(NO_LANGUAGE_SERVER.contains("`shell_cargo`"));
}

/// A prompt's diagnostics are served for the worktree only, and a later
/// prompt without them clears them, so stale diagnostics never pass for
/// current ones.
#[test]
fn serves_the_worktree_part_and_clears_on_a_bare_prompt() {
    let store = store();
    store.replace(Some(&editor_answer()));
    let all = compact(&store, &Value::Null);
    assert!(all.contains("src/lib.rs:2:1: error: in worktree"));
    assert!(!all.contains("user checkout"));
    store.replace(None);
    assert!(compact(&store, &json!({})).ends_with(NO_SNAPSHOT));
}

/// The `path` filter keeps one directory; a path that is absolute or climbs
/// with `..` is refused, since the agent addresses files
/// relative to its worktree only.
#[test]
fn filters_by_relative_path_and_refuses_others() {
    let store = store();
    store.replace(Some(&editor_answer()));
    let tests = compact(&store, &json!({ "path": "./tests" }));
    assert!(tests.contains("tests/t.rs") && !tests.contains("src/lib.rs"));
    for bad in [
        json!({ "path": "/etc" }),
        json!({ "path": "../x" }),
        json!({ "path": 3 }),
    ] {
        assert!(store.answer(&bad).is_err(), "{bad}");
    }
}

/// A list longer than the compact cap comes with the full list, which the
/// service keeps behind an `output_read` handle, so nothing is lost; a short
/// list has no full copy, so no handle is spent on it.
#[test]
fn a_long_list_comes_with_the_full_one() {
    use collective::diagnostics::MAX_SHOWN_DIAGNOSTICS;

    let store = store();
    let many: Vec<Value> = (0..=MAX_SHOWN_DIAGNOSTICS)
        .map(|line| {
            json!({ "buffer": 1, "path": "/data/agents/claude-1/a.rs", "line": line,
            "col": 0, "endLine": line, "endCol": 1, "severity": "warning", "message": "w" })
        })
        .collect();
    store.replace(Some(&Value::Array(many)));
    let answer = store.answer(&json!({})).unwrap();
    assert!(answer.compact.ends_with("1 more diagnostic not shown"));
    let full = answer.full.unwrap();
    assert_eq!(full.lines().count(), 1 + MAX_SHOWN_DIAGNOSTICS + 1);
    store.replace(Some(&editor_answer()));
    assert_eq!(store.answer(&json!({})).unwrap().full, None);
}
