//! `ruvi_help` end to end: every agent answers from the help that came with
//! the last prompt, until the user takes the permission back.

use serde_json::{Value, json};

use super::chat::start;
use super::{Fixture, call};

/// Prompt that makes the fake driver ask how to undo.
pub const HELP_PROMPT: &str = "ask the help how to undo";

pub fn an_agent_asks_ruvis_help(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let (first, second) = (start(&sup, fx), start(&sup, fx));
    let ask = |id: &str, more: &Value| {
        let mut params = json!({ "repoPath": fx.repo, "id": id, "prompt": HELP_PROMPT });
        if !more.is_null() {
            params["help"] = more["help"].clone();
        }
        let answer = call(&sup, "agent/prompt", &params).unwrap()["text"].clone();
        answer.as_str().unwrap().to_owned()
    };
    let help = json!({ "help": {
        "topics": [{ "name": "editing", "title": "Editing", "aliases": [], "text": "`u`: undo" }],
        "keys": { "leader": ",", "localLeader": ",", "keys": [], "off": [], "commands": [] },
    } });

    assert!(ask(&first, &Value::Null).contains("`help-read`"));
    let told = ask(&first, &help);
    assert!(told.contains("`u`: undo"), "{told}");
    assert_eq!(ask(&second, &Value::Null), told);
    assert!(ask(&second, &json!({ "help": null })).contains("`help-read`"));

    for id in [first, second] {
        let params = json!({ "repoPath": fx.repo, "id": id });
        call(&sup, "agent/stop", &params).unwrap();
    }
    println!("test an_agent_asks_ruvis_help ... ok");
}
