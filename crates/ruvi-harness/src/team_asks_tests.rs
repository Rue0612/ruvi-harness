use ruvi_plugin_sdk::protocol::TabRef;

use super::*;

fn ask(tool: &str, summary: &str, input: &str) -> Ask {
    Ask {
        tool: tool.to_owned(),
        summary: summary.to_owned(),
        input: input.to_owned(),
        hash: String::new(),
    }
}

const AT: ChatBlockRef = ChatBlockRef {
    tab: TabRef(1),
    block: 2,
};

#[test]
fn a_card_says_what_its_agent_wants_to_do() {
    let ask = |tool: &str| ask(tool, "", "");
    let shell = || ask(TOOL_SHELL);
    assert_eq!(asked(&[shell()]), "run a command");
    assert_eq!(asked(&[shell(), shell()]), "run 2 commands");
    assert_eq!(asked(&[ask("WebFetch")]), "use a tool");
    assert_eq!(asked(&[shell(), ask("WebFetch")]), "use 2 tools");
}

#[test]
fn a_question_has_the_whole_call_and_starts_on_the_no() {
    let short = card(&ask("shell", "ls", "{\"command\":\"ls\"}"), AT).unwrap();
    assert_eq!(short.title, "Allow shell? ls");
    assert_eq!(short.message, "Input: {\"command\":\"ls\"}");
    assert_eq!(short.default_id.as_deref(), Some(DENY));
    assert_eq!(short.cancel_id, None, "a closed chat is no answer");
    assert_eq!(short.chat, Some(AT));

    let long = "x".repeat(TITLE_LIMIT);
    let asked = card(&ask("shell", &long, "{}"), AT).unwrap();
    assert_eq!(asked.title, "Allow shell?");
    assert_eq!(asked.message, format!("{long}\nInput: {{}}"));
    let lines = card(&ask("shell", "ls\nrm -r .", "{}"), AT).unwrap();
    assert_eq!(lines.message, "ls\nrm -r .\nInput: {}", "no line is hidden");

    assert_eq!(card(&ask("shell", "ls", &"x".repeat(3000)), AT), None);
}
