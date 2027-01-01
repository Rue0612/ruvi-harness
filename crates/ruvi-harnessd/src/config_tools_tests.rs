//! Tests for `[plugin.ruvi-harness.config.tools.<id>]` tables and what an
//! installed tool says of itself.

use std::fs;

use super::*;
use crate::config::HarnessConfig;

const URL: &str = "https://example.com/tool";
const MANIFEST: &str = r#"
[tool]
name = "probe"
description = "Says what it gets."
needs = ["terminal", "run-project"]
[tool.input_schema]
type = "object"
properties = { text = { type = "string" } }
"#;

/// Where Ruvi installs, with `ids` installed there from `manifest`.
fn installed(ids: &[&str], manifest: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for id in ids {
        let dir = tmp.path().join("ruvi-harness").join(id);
        fs::create_dir_all(dir.join("source")).unwrap();
        let file = format!("url = \"{URL}\"\nexecutable = \"probe\"\n");
        fs::write(dir.join("installed.toml"), file).unwrap();
        fs::write(dir.join("source/ruvi-sidecar.toml"), manifest).unwrap();
    }
    tmp
}

fn config(allow: &Value) -> ToolConfig {
    let table = json!({ "url": URL, "version": "0.1", "allow": allow });
    serde_json::from_value(table).unwrap()
}

fn refusal(manifest: &str) -> String {
    let dir = installed(&["probe"], manifest);
    let config = config(&json!(["terminal", "run-project"]));
    config.resolve("probe", dir.path()).unwrap_err().to_string()
}

#[test]
fn a_tool_is_what_its_installed_version_says() {
    let dir = installed(&["probe"], MANIFEST);
    let config = config(&json!(["run-project", "terminal"]));
    let tool = config.resolve("probe", dir.path()).unwrap();
    assert_eq!(
        tool.program,
        dir.path().join("ruvi-harness/probe/bin/probe")
    );
    assert_eq!(tool.idle, Duration::from_secs(300));
    let definition = json!({
        "name": "probe",
        "description": "Says what it gets.",
        "inputSchema": { "type": "object", "properties": { "text": { "type": "string" } } },
    });
    assert_eq!(tool.definition, definition);
    assert!(tool.has(ToolRight::Terminal) && tool.has(ToolRight::RunProject));
}

/// A new version that asks for more waits for the user, and one that asks for
/// less gets less than the user allows.
#[test]
fn it_gets_what_it_needs_and_the_user_allows() {
    let dir = installed(&["probe"], MANIFEST);
    for allow in [json!([]), json!(["terminal"])] {
        let err = config(&allow).resolve("probe", dir.path()).unwrap_err();
        assert!(err.to_string().contains("to its `allow`"), "{err}");
    }
    let fewer = MANIFEST.replace(", \"run-project\"", "");
    let dir = installed(&["probe"], &fewer);
    let config = config(&json!(["terminal", "run-project"]));
    let tool = config.resolve("probe", dir.path()).unwrap();
    assert_eq!(tool.rights, [ToolRight::Terminal]);
    // Nothing the harness doesn't know can be asked for.
    let unknown = MANIFEST.replace("run-project", "network");
    assert!(refusal(&unknown).contains("unknown variant"));
}

#[test]
fn a_text_that_could_pass_for_something_else_is_refused() {
    let named = |name: &str| refusal(&MANIFEST.replace("\"probe\"", &format!("\"{name}\"")));
    for name in ["shell_cargo", "team_form"] {
        assert!(named(name).contains("the harness has its own"), "{name}");
    }
    let long = "x".repeat(MAX_NAME_LEN + 1);
    for name in ["", "Probe", "a__b", "a-b", "a b", &long] {
        assert!(named(name).contains("its name must have"), "{name}");
    }
    let described = |text: &str| refusal(&MANIFEST.replace("Says what it gets.", text));
    assert!(described("a\\u200bb").contains("hidden characters"));
    assert!(described(&"x".repeat(MAX_DEFINITION_LEN)).contains("more than"));
    let hidden = MANIFEST.replace("text = {", "\"te\\u202ext\" = {");
    assert!(refusal(&hidden).contains("hidden characters"));
    assert!(refusal(&MANIFEST.replace("\"object\"", "\"string\"")).contains("input_schema"));
    let more = MANIFEST.replace("needs", "command = \"x\"\nneeds");
    assert!(refusal(&more).contains("unknown field"));
}

#[test]
fn only_what_ruvi_installed_from_that_url_is_used() {
    let dir = installed(&["probe"], MANIFEST);
    let mut config = config(&json!(["terminal", "run-project"]));
    let err = config.resolve("other", dir.path()).unwrap_err().to_string();
    assert!(err.contains("no tool installed") && err.contains("ruvi --sync"));
    for id in ["../probe", "a/b", "..", ""] {
        let err = config.resolve(id, dir.path()).unwrap_err().to_string();
        assert!(err.contains("its id can only have"), "{id}: {err}");
    }
    config.url.push('2');
    let err = config.resolve("probe", dir.path()).unwrap_err().to_string();
    assert!(err.contains("came from"), "{err}");
}

#[test]
fn two_tools_never_share_a_name() {
    let dir = installed(&["one", "two"], MANIFEST);
    let table = json!({ "url": URL, "version": "0.1", "allow": ["terminal", "run-project"] });
    let config = json!({ "tools": { "one": table, "two": table } });
    let (config, problem) = HarnessConfig::from_value(&config);
    assert_eq!(problem, None);
    let err = resolve_all(&config.tools, dir.path()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "tool `two`: another tool is named `probe` too"
    );
}

#[test]
fn an_unknown_key_or_right_is_told() {
    for (key, value) in [("allow", json!(["network"])), ("command", json!("x"))] {
        let mut table = json!({ "url": URL, "version": "0.1" });
        table[key] = value;
        let (_, problem) = HarnessConfig::from_value(&json!({ "tools": { "one": table } }));
        assert!(problem.is_some(), "{key}");
    }
}
