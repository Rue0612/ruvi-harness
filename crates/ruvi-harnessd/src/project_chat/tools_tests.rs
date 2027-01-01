//! Tests for the tools of the project's chat.

use super::*;
use crate::agent_mcp_service::AGENT_TOOLS;
use crate::project_chat::PROJECT_CHAT;
use crate::test_agent::{ID, fixture};

/// Has every tool an agent can have, and answers each.
struct Everything;

impl AgentToolService for Everything {
    fn handle(&self, _: &McpCaller, message: &Value) -> Option<Value> {
        let named = |name: &&str| json!({ "name": name });
        let extra = ["send_form", "a_tool_of_tomorrow"];
        let tools: Vec<Value> = AGENT_TOOLS.iter().chain(&extra).map(named).collect();
        let result = if message["method"] == TOOLS_LIST {
            json!({ "tools": tools })
        } else {
            tool_text("inner")
        };
        Some(json!({ "id": 1, "result": result }))
    }
}

fn block(kind: &str, text: &str) -> Block {
    Block {
        writer: "a".to_owned(),
        block: 1,
        kind: kind.to_owned(),
        text: text.to_owned(),
        names: None,
        at: None,
    }
}

fn ask(tools: &ReadingTools, method: &str, params: &Value) -> Value {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let answer = tools.handle(&McpCaller::new(PROJECT_CHAT), &message);
    answer.unwrap()
}

#[test]
fn it_reads_opens_agents_and_proposes_plans() {
    let fx = fixture();
    let chat = ChatKey::new(&fx.repo, PROJECT_CHAT).unwrap();
    let project = ProjectOfChat {
        supervisor: fx.sup.clone(),
        root: fx.repo.clone(),
        chat,
    };
    let tools = ReadingTools::new(Arc::new(Everything), Some(project));
    let list = ask(&tools, TOOLS_LIST, &Value::Null);
    let listed = list["result"]["tools"].as_array().unwrap().iter();
    let listed: Vec<&str> = listed.map(|tool| tool["name"].as_str().unwrap()).collect();
    let own = [TOOL_CHAT_SEARCH, TOOL_PROJECT_STATUS, TOOL_OPEN_AGENT];
    assert_eq!(
        listed,
        [
            "output_read",
            "lsp_diagnostics",
            "chat_read",
            "read_slice",
            "read_symbol",
            "repo_map",
            "list_files",
            "search_text",
            "propose_team",
            "ruvi_help",
            "memory_search",
            own[0],
            own[1],
            own[2],
        ]
    );
    let call = |name: &str| {
        ask(
            &tools,
            TOOLS_CALL,
            &json!({ "name": name, "arguments": {} }),
        )
    };
    for name in AGENT_TOOLS
        .iter()
        .chain(&["send_form", "a_tool_of_tomorrow", ""])
    {
        let refused = call(name)["error"]["code"] == METHOD_NOT_FOUND;
        assert_eq!(refused, !listed.contains(name), "{name}");
    }
    let status = call(TOOL_PROJECT_STATUS);
    assert!(
        status["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(ID)
    );
}

/// The agent that organizes the code map has no business with the others.
#[test]
fn outside_the_projects_chat_it_only_reads_files() {
    let tools = ReadingTools::new(Arc::new(Everything), None);
    let list = ask(&tools, TOOLS_LIST, &Value::Null);
    let listed = list["result"]["tools"].as_array().unwrap();
    assert_eq!(listed.len(), READING_TOOLS.len());
    let own = [
        TOOL_CHAT_SEARCH,
        TOOL_PROJECT_STATUS,
        TOOL_OPEN_AGENT,
        "send_form",
    ];
    for name in own.iter().chain(PROJECT_TOOLS) {
        let called = ask(&tools, TOOLS_CALL, &json!({ "name": name }));
        assert_eq!(called["error"]["code"], METHOD_NOT_FOUND, "{name}");
    }
}

#[test]
fn a_search_finds_what_was_said_with_all_the_words() {
    let blocks = [
        block("user", "The Parser is slow"),
        block("tool", "parser slow"),
        block("agent", "The parser reads twice, so it is slow."),
        block("user", "and the lexer?"),
    ];
    let find = |query: &str, skip| {
        let query = query.to_owned();
        search(&blocks, &Search { query, skip })
    };
    let found = find("slow parser", 0).unwrap();
    let at = |text: &str| found.find(text).unwrap();
    assert!(at("reads twice") < at("The Parser is slow"), "{found}");
    assert_eq!(found.matches("\"from\"").count(), 2, "no tool call");
    assert!(!find("slow parser", 1).unwrap().contains("twice"));
    assert!(find("nothing like it", 0).is_err() && find(" ", 0).is_err());
}

#[test]
fn a_search_with_too_many_answers_says_how_to_go_on() {
    let long = format!("word {}", "x".repeat(FOUND_BYTES / 2));
    let blocks = [
        block("user", "word"),
        block("agent", &long),
        block("agent", &long),
    ];
    let query = || "word".to_owned();
    let first = search(
        &blocks,
        &Search {
            query: query(),
            skip: 0,
        },
    )
    .unwrap();
    assert!(
        first.ends_with("2 older: ask again with `skip`: 1"),
        "{first}"
    );
}
