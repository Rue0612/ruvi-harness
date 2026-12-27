//! `review/words` end to end, on the fake driver: one Plan-mode turn explains
//! every node, says what it cost, and is not paid for twice.

use serde_json::{Value, json};

use super::{COST_MICROS, Fixture, USAGE_TOKENS, call, start_agent};

/// How the daemon's question starts.
pub const WORDS_PROMPT_START: &str = "You are explaining the work you just did";

/// What the fake driver answers to it.
pub fn answer(mode: &Value) -> String {
    let mode = mode.as_str().unwrap_or_default();
    format!("1: In {mode} mode.\n2: Now 43.\n9: Nobody asked.")
}

pub fn the_agent_explains_every_node_once(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let ask = |head: &str, kept_only: bool| {
        let params = json!({
            "repoPath": fx.repo, "id": id, "base": "b", "head": head, "keptOnly": kept_only,
            "nodes": [
                { "id": "summary", "title": "Walkthrough", "path": null },
                { "id": "sym:answer", "title": "answer", "path": "src/lib.rs" },
            ],
        });
        call(&sup, "review/words", &params).unwrap()
    };
    let nothing = json!({ "words": {}, "turnUsage": null });
    assert_eq!(ask("h", true), nothing, "asking what was kept is free");

    let words = json!({ "summary": "In plan mode.", "sym:answer": "Now 43." });
    let first = ask("h", false);
    assert_eq!(first["words"], words);
    assert_eq!(first["turnUsage"]["tokens"], USAGE_TOKENS);
    assert_eq!(first["turnUsage"]["costMicros"], COST_MICROS);

    let kept = json!({ "words": words, "turnUsage": null });
    assert_eq!(ask("h", false), kept);
    assert_eq!(ask("h", true), kept);
    assert_eq!(ask("other", true), nothing);
    let stop = json!({ "repoPath": fx.repo, "id": id });
    call(&sup, "agent/stop", &stop).unwrap();
    println!("test the_agent_explains_every_node_once ... ok");
}
