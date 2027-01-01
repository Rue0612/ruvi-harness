//! Tests for the tools of the project's chat.

use super::*;
use crate::agent_mcp_service::AGENT_TOOLS;
use crate::config::HarnessConfig;
use crate::project_chat::PROJECT_CHAT;
use crate::project_chat::opened::Message;
use crate::test_agent::{Fixture, ID, fixture, fixture_with_config};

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
fn it_reads_opens_agents_and_proposes_plans_and_notes() {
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
            "memory_propose",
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

fn tools_of(fx: &Fixture) -> ReadingTools {
    let project = ProjectOfChat {
        supervisor: fx.sup.clone(),
        root: fx.repo.clone(),
        chat: ChatKey::new(&fx.repo, PROJECT_CHAT).unwrap(),
    };
    ReadingTools::new(Arc::new(Everything), Some(project))
}

/// A note comes from what the user talks about, never from what an agent of a
/// team said when it gave up.
#[test]
fn it_writes_notes_only_while_it_answers_the_user() {
    let fx = fixture();
    let tools = tools_of(&fx);
    let text = || {
        let params = json!({ "name": TOOL_MEMORY_PROPOSE, "arguments": {} });
        let answer = ask(&tools, TOOLS_CALL, &params);
        let result = &answer["result"];
        (
            result["isError"] == true,
            result["content"][0]["text"].as_str().unwrap().to_owned(),
        )
    };
    assert_eq!(text(), (true, NO_NOTES.to_owned()));
    let key = ChatKey::new(&fx.repo, PROJECT_CHAT).unwrap();
    let woken = Message::waking("It is stuck", "why".to_owned());
    let answer = fx.sup.project_chats.answer(&key, Some(Arc::new(woken)));
    assert_eq!(text(), (true, NO_NOTES.to_owned()));
    drop(answer);
    let req = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT, "prompt": "how?" });
    let message = Message::new(&serde_json::from_value(req).unwrap());
    let _answer = fx.sup.project_chats.answer(&key, Some(Arc::new(message)));
    assert_eq!(text(), (false, "inner".to_owned()));
}

/// Nothing of this chat goes to the disk then.
#[test]
fn it_writes_no_notes_when_its_messages_stay_in_memory() {
    let fx = fixture_with_config(HarnessConfig {
        saved_chats_days: 0,
        ..HarnessConfig::default()
    });
    let tools = tools_of(&fx);
    let list = ask(&tools, TOOLS_LIST, &Value::Null);
    assert!(list.to_string().contains(TOOL_MEMORY_SEARCH));
    assert!(!list.to_string().contains(TOOL_MEMORY_PROPOSE));
    let called = ask(&tools, TOOLS_CALL, &json!({ "name": TOOL_MEMORY_PROPOSE }));
    assert_eq!(called["error"]["code"], METHOD_NOT_FOUND);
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
