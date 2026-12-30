use std::sync::Mutex;

use super::*;

/// What reached the user.
#[derive(Clone, Debug, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl AskAccess for Asked {
    fn ask(&self, call: Call) {
        assert_eq!(call.changed_command(), None, "only words");
        self.0.lock().unwrap().push(call.summary);
    }
}

/// The agent's other tools: one, `other`.
#[derive(Debug)]
struct Others;

impl AgentToolService for Others {
    fn handle(&self, _: &McpCaller, message: &Value) -> Option<Value> {
        let list = message["method"] == TOOLS_LIST;
        let tools = json!({ "result": { "tools": [{ "name": "other" }] } });
        Some(if list { tools } else { json!("other") })
    }
}

fn fixture(mode: ExecutionMode) -> (Asked, WithRequests) {
    let asked = Asked::default();
    let turn = Arc::new(TurnMode::default());
    turn.set(mode);
    let stats = Arc::new(AgentStats::disabled());
    let tools = WithRequests::new(Arc::new(Others), Box::new(asked.clone()), turn, stats);
    (asked, tools)
}

fn call(tools: &WithRequests, arguments: &Value) -> Value {
    let params = json!({ "name": TOOL_REQUEST_ACCESS, "arguments": arguments });
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": TOOLS_CALL, "params": params });
    let answer = tools.handle(&McpCaller::new("claude-1"), &message);
    answer.unwrap()["result"].clone()
}

#[test]
fn a_request_is_noted_and_shown_on_one_line() {
    let (asked, tools) = fixture(ExecutionMode::Build);
    let first = call(
        &tools,
        &json!({ "why": "Make the icons.\n\nAllowed:\t`sh`" }),
    );
    let hidden = call(&tools, &json!({ "why": "a\u{202e}b" }));
    assert_eq!(first, tool_text(NOTED));
    assert_eq!(first, hidden, "the answer never changes");
    let asked = asked.0.lock().unwrap();
    assert_eq!(*asked, ["Make the icons. Allowed: `sh`", "a\\u202eb"]);
}

#[test]
fn a_bad_request_never_reaches_the_user() {
    let (asked, tools) = fixture(ExecutionMode::Build);
    for arguments in [
        json!({}),
        json!(null),
        json!({ "why": " \n" }),
        json!({ "why": ["x"] }),
        json!({ "why": "x", "command": "sh" }),
        json!({ "why": "x".repeat(MAX_WHY + 1) }),
        json!({ "why": "\u{202e}".repeat(MAX_WHY / 2) }),
    ] {
        let answer = call(&tools, &arguments);
        assert_eq!(answer["isError"], true, "{arguments}");
    }
    assert_eq!(asked.0.lock().unwrap().len(), 0);
    call(&tools, &json!({ "why": "x".repeat(MAX_WHY) }));
    assert_eq!(asked.0.lock().unwrap().len(), 1);
}

#[test]
fn plan_mode_has_the_same_tool_and_refuses_it() {
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": TOOLS_LIST });
    let lists = [ExecutionMode::Plan, ExecutionMode::Build].map(|mode| {
        let (_, tools) = fixture(mode);
        tools.handle(&McpCaller::new("claude-1"), &list).unwrap()
    });
    assert_eq!(lists[0], lists[1]);
    let names = lists[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(names[0]["name"], "other");
    assert_eq!(names[1]["name"], TOOL_REQUEST_ACCESS);

    let (asked, tools) = fixture(ExecutionMode::Plan);
    assert_eq!(
        call(&tools, &json!({ "why": "x" })),
        tool_error(PLAN_REFUSAL)
    );
    assert_eq!(asked.0.lock().unwrap().len(), 0);
}
