//! What `ruvi_help` finds, and what it says about keys the user changed.

use super::*;
use crate::agent_output_read::tool_text;

const PAGE: &str = "# Windows\n\n## Splits\n\nThe screen never splits.\n\n\
    - `<C-w>c` — Close the window\n- `<leader>sf` — Search files\n";

fn help() -> Value {
    json!({
        "topics": [
            { "name": "splits", "title": "Windows", "aliases": ["windows"], "text": PAGE },
            { "name": "editing", "title": "Editing", "aliases": [],
              "text": "# Editing\n\n- `u` — Undo the last change\n- `gc` — Comment\n" },
        ],
        "keys": {
            "leader": "<Space>",
            "localLeader": "<Space>",
            "keys": [
                { "context": "normal", "keys": "<Space>ff", "desc": "[S]earch [F]iles" },
                { "context": "normal", "keys": "gd", "desc": "Go to definition" },
            ],
            "off": [
                { "context": "normal", "keys": "<Space>sf", "desc": "[S]earch [F]iles" },
                { "context": "normal", "keys": "gc", "desc": "" },
            ],
            "commands": [
                { "name": "harness", "desc": "Start\nan agent",
                  "args": [{ "name": "map", "desc": "Show the map" }] },
            ],
        },
    })
}

fn store(help: &Value) -> HelpStore {
    let store = HelpStore::default();
    store.take(&mut json!({ "help": help }));
    store
}

fn ask(arguments: &Value) -> String {
    store(&help()).answer(arguments).unwrap()
}

/// The help leaves the prompt's params, so nothing after reads it.
#[test]
fn the_help_is_taken_out_of_the_prompt() {
    let mut params = json!({ "id": "a", "help": help() });
    HelpStore::default().take(&mut params);
    assert_eq!(params, json!({ "id": "a" }));
}

/// A key in effect comes before the pages, and only what matches is shown.
#[test]
fn a_query_finds_keys_and_lines() {
    let text = ask(&json!({ "query": "how do I search files?" }));
    assert!(
        text.starts_with("Keys now:\n- `<Space>ff` (normal): Search Files\n"),
        "{text}"
    );
    assert!(
        text.contains("splits:8 (Splits): - `<leader>sf` — Search files"),
        "{text}"
    );
    assert!(!text.contains("Undo"), "{text}");
    assert!(text.contains("`<leader>` is `<Space>`"), "{text}");
}

/// The pages name the default keys, which are wrong for a user who changed
/// them.
#[test]
fn a_changed_default_is_told_with_its_new_key() {
    let text = ask(&json!({ "topic": "windows" }));
    let told = "- `<Space>sf` (normal) was changed. Search Files: `<Space>ff`.";
    assert!(text.contains(told), "{text}");
    assert!(!text.contains("`gc`"), "{text}");
    let text = ask(&json!({ "topic": "editing" }));
    assert!(text.contains("- `gc` (normal) was turned off."), "{text}");
}

#[test]
fn a_changed_default_says_what_the_key_does_now() {
    let mut help = help();
    help["keys"]["keys"] = json!([{ "context": "normal", "keys": "<Space>sf", "desc": "Fold" }]);
    let text = store(&help).answer(&json!({ "topic": "splits" })).unwrap();
    let told = "- `<Space>sf` (normal) was changed and now does: Fold. Search Files: no key.";
    assert!(text.contains(told), "{text}");
}

/// A key is found as Ruvi shows it and as the pages write it.
#[test]
fn a_query_can_be_a_key() {
    for query in ["gd", "what does <leader>ff do", "`<Space>ff`"] {
        let text = ask(&json!({ "query": query }));
        let key = if query == "gd" { "gd" } else { "<Space>ff" };
        assert!(
            text.starts_with(&format!("Keys now:\n- `{key}` ")),
            "{query}: {text}"
        );
    }
}

/// A plugin wrote its command's text: it is one line, and named as such.
#[test]
fn commands_of_plugins_are_found() {
    let text = ask(&json!({ "query": "agent map" }));
    let told = "Commands added by plugins, in their words:\n\
        - `:harness`: Start an agent. Values: map (Show the map)\n";
    assert!(text.contains(told), "{text}");
}

#[test]
fn a_page_opens_at_a_line() {
    let text = ask(&json!({ "topic": "splits", "line": 7 }));
    assert!(text.starts_with("splits, lines 4-8 of 8\n"), "{text}");
    assert!(!text.contains("# Windows"), "{text}");
    let past = store(&help()).answer(&json!({ "topic": "splits", "line": 9 }));
    assert_eq!(past.unwrap_err(), "splits has 8 lines");
}

/// A long page comes in parts, and says where the next one starts.
#[test]
fn a_long_page_comes_in_parts() {
    let mut help = help();
    let page: Vec<String> = (1..=200).map(|n| format!("line {n}")).collect();
    help["topics"][0]["text"] = json!(page.join("\n"));
    let store = store(&help);
    let text = store.answer(&json!({ "topic": "splits" })).unwrap();
    assert!(
        text.starts_with("splits, lines 1-60 of 200 (more: line 61)\n"),
        "{text}"
    );
    assert!(
        text.contains("line 60\n") && !text.contains("line 61\n"),
        "{text}"
    );

    let mut help = self::help();
    help["topics"][0]["text"] = json!(format!("{}\n", "é".repeat(5000)).repeat(3));
    let text = self::store(&help)
        .answer(&json!({ "topic": "splits" }))
        .unwrap();
    assert!(text.starts_with("splits, lines 1-1 of 3 (more: line 2)\n"));
}

#[test]
fn without_a_question_it_lists_the_pages() {
    let text = ask(&json!({}));
    assert!(
        text.contains("splits: Windows\nediting: Editing\n"),
        "{text}"
    );
    let unknown = store(&help()).answer(&json!({ "topic": "nope" }));
    assert_eq!(
        unknown.unwrap_err(),
        "no page `nope`. Pages: splits, editing"
    );
    let nothing = ask(&json!({ "query": "zebra" }));
    assert!(
        nothing.starts_with("Nothing in this Ruvi's help matches."),
        "{nothing}"
    );
}

/// Without the user's yes the tool says how to allow it, and a permission
/// that was taken back also takes back what came before.
#[test]
fn without_the_permission_it_says_what_to_do() {
    let never = HelpStore::default().answer(&json!({})).unwrap_err();
    assert!(never.contains("`help-read`"), "{never}");
    let store = store(&help());
    // A prompt whose Ruvi did not answer keeps what there is.
    store.take(&mut json!({}));
    assert!(store.answer(&json!({})).is_ok());
    store.take(&mut json!({ "help": null }));
    assert_eq!(store.answer(&json!({})).unwrap_err(), never);
}

struct Tools;

impl AgentToolService for Tools {
    fn handle(&self, _caller: &McpCaller, message: &Value) -> Option<Value> {
        Some(if message["method"] == TOOLS_LIST {
            json!({ "result": { "tools": [{ "name": "other" }] } })
        } else {
            json!({ "result": tool_text("other") })
        })
    }
}

/// The tool joins the agent's others, which still answer.
#[test]
fn an_agent_sees_and_calls_the_tool() {
    let dir = tempfile::tempdir().unwrap();
    let stats = Arc::new(AgentStats::open(dir.path(), "a-1"));
    let tools = WithHelp::new(Arc::new(Tools), store(&help()), stats);
    let ask = |message: Value| tools.handle(&McpCaller::new("a-1"), &message).unwrap();
    let list = ask(json!({ "id": 1, "method": TOOLS_LIST }));
    assert_eq!(list["result"]["tools"][1]["name"], TOOL_RUVI_HELP);
    let call = |name: &str, arguments: Value| {
        ask(json!({ "id": 2, "method": TOOLS_CALL,
            "params": { "name": name, "arguments": arguments } }))
    };
    let answer = call(TOOL_RUVI_HELP, json!({ "query": "undo" }));
    assert_eq!(answer["id"], 2);
    assert!(
        answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("editing:3")
    );
    assert_eq!(call("other", json!({}))["result"], tool_text("other"));
    assert_eq!(
        call(TOOL_RUVI_HELP, json!({ "topic": "nope" }))["result"]["isError"],
        true
    );
}
/// The small words of a question are keys too, and are not what it asks.
#[test]
fn a_question_is_not_about_its_small_words() {
    let mut help = help();
    let keys = help["keys"]["keys"].as_array_mut().unwrap();
    for key in ["I", "do", "a"] {
        keys.push(json!({ "context": "normal", "keys": key, "desc": "Something else" }));
    }
    let store = store(&help);
    let ask = |query: &str| store.answer(&json!({ "query": query })).unwrap();
    let text = ask("how do I undo a change");
    assert!(
        text.starts_with("Pages, as topic:line (section):\nediting:3 "),
        "{text}"
    );
    assert!(!text.contains("Something else"), "{text}");
    assert!(ask("do").starts_with("Keys now:\n- `do` "));
}

/// A long line has more words by chance: the short one that says it wins.
#[test]
fn a_short_line_wins_over_a_long_one() {
    let mut help = help();
    let long = "One of many words about how to close things and much more. ".repeat(9);
    help["topics"][1]["text"] = json!(format!("# Editing\n\nA window. {long}\n"));
    let text = store(&help)
        .answer(&json!({ "query": "close window" }))
        .unwrap();
    let first = text.lines().nth(1).unwrap();
    assert!(first.starts_with("splits:7 "), "{text}");
}
