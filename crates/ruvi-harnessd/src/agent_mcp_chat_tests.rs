//! `chat_read` over an agent's MCP socket.

use collective::compact::outputs::MAX_READ_LINES;
use collective::store::CollectiveStore;

use super::*;
use crate::agent_chat_read::MarkedMessage;

fn call(tools: &AgentCapsuleTools, method: &str, params: &Value) -> Value {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    tools.handle(&McpCaller::new("a-1"), &message).unwrap()["result"].clone()
}

fn chat_read(tools: &AgentCapsuleTools) -> Value {
    let params = json!({ "name": TOOL_CHAT_READ, "arguments": { "message": 1 } });
    call(tools, TOOLS_CALL, &params)
}

fn lists_it(tools: &AgentCapsuleTools) -> bool {
    let list = call(tools, TOOLS_LIST, &Value::Null);
    let names = list["tools"].as_array().unwrap();
    names.iter().any(|tool| tool["name"] == TOOL_CHAT_READ)
}

fn bare(dir: &std::path::Path) -> AgentCapsuleTools {
    AgentCapsuleTools::new(McpHandler::new(CollectiveStore::new(dir.join("data"))))
}

fn marking(dir: &std::path::Path, text: &str) -> AgentCapsuleTools {
    let marked = Arc::new(MarkedMessages::default());
    marked.replace(vec![MarkedMessage {
        name: "a note".to_owned(),
        text: text.to_owned(),
    }]);
    bare(dir).with_marked(marked)
}

/// The tool is there once the supervisor gives the agent its store.
#[test]
fn chat_read_serves_the_store_it_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let tools = marking(dir.path(), "hello");
    assert!(lists_it(&tools));
    assert_eq!(chat_read(&tools)["content"][0]["text"], "1. a note\nhello");

    let without = bare(dir.path());
    assert!(!lists_it(&without));
    assert_eq!(chat_read(&without)["isError"], true);
}

/// A long message comes as its first page, and `output_read` has the rest.
#[test]
fn a_long_message_is_paged() {
    let dir = tempfile::tempdir().unwrap();
    let tools = marking(dir.path(), &"line\n".repeat(MAX_READ_LINES));
    let answer = chat_read(&tools);
    let text = answer["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("1. a note\nline\n"), "{text}");
    let end = "\n[lines 1-200 of 201; next offset 201]\nfull output: output_read out-1";
    assert!(text.ends_with(end), "{text}");
}
