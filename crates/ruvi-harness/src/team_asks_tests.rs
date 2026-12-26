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

fn name_ask() -> Ask {
    ask(
        TOOL_TEAM_FORM,
        "New name `Total` in contract `Count`\nNow: pub fn count() -> u64",
        r#"{"contract":"Count","form":"change_contract","signature":"pub fn count() -> Total"}"#,
    )
}

#[test]
fn a_new_name_is_a_yes_or_no_about_the_signature() {
    let card = card(&name_ask(), AT).unwrap();
    assert_eq!(card.title, "New name `Total` in contract `Count`?");
    assert_eq!(
        card.message,
        "Now: pub fn count() -> u64\nAsked: pub fn count() -> Total"
    );
    let labels: Vec<_> = card.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["No", "Yes"]);
    assert_eq!(card.default_id.as_deref(), Some(DENY));
    assert_eq!(card.cancel_id, None);
    assert_eq!(card.choices[1].shortcut, None, "no stray key says yes");

    assert_eq!(
        words(&name_ask()),
        "New name `Total` in contract `Count`\nNow: pub fn count() -> u64\n\
         Asked: pub fn count() -> Total"
    );
    assert_eq!(asked(&[name_ask()]), "add a new name");
    assert_eq!(listed(&name_ask()), "New name `Total`?");
}

#[test]
fn many_new_names_still_show_all_of_them() {
    let mut many = name_ask();
    let names = "`Alphabetical`, `Betatesters`, `Gammaradiation`, `Deltaplanes`";
    many.summary = format!("New names {names} in contract `Count`\nNow: fn a()");
    let card = card(&many, AT).unwrap();
    assert_eq!(card.title, "Allow a new name?");
    assert!(card.message.starts_with(&format!("New names {names}")));
}
