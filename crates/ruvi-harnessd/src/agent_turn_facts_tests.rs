use serde_json::{Value, json};

use super::TurnFacts;
use crate::agent_zone_c::EXIT_CODE_META;

fn ended(code: &Value) -> Value {
    json!({ "content": [], "_meta": { EXIT_CODE_META: code } })
}

#[test]
fn commands_say_how_they_ended() {
    let mut facts = TurnFacts::default();
    let test = json!({ "args": ["test", "-p", "counter"] });
    facts.note("shell_cargo", &test, &ended(&json!(101)));
    facts.note("verify", &json!({}), &ended(&json!(0)));
    let checks: Vec<_> = facts
        .checks
        .iter()
        .map(|check| (check.command.as_str(), check.passed))
        .collect();
    assert_eq!(checks, [("cargo test -p counter", false), ("verify", true)]);
}

#[test]
fn a_call_that_was_refused_or_stopped_says_nothing() {
    let mut facts = TurnFacts::default();
    let args = json!({ "args": ["test"], "path": "a.rs", "qualname": "f" });
    let refused = json!({ "isError": true });
    facts.note("shell_cargo", &args, &refused);
    facts.note("edit_symbol", &args, &refused);
    facts.note("shell_cargo", &args, &ended(&Value::Null));
    facts.note("shell_git", &args, &ended(&json!(0)));
    assert_eq!(facts, TurnFacts::default());
}

#[test]
fn an_edited_symbol_is_named_on_one_line() {
    let mut facts = TurnFacts::default();
    let edit = json!({ "path": "src/a.rs", "qualname": "Counter::add\n" });
    facts.note("edit_symbol", &edit, &json!({ "content": [] }));
    assert_eq!(facts.symbols, [r"src/a.rs#Counter::add\u000a"]);
}
