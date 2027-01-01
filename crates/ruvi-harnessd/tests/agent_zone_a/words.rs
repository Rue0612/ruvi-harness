//! `review/words` end to end, on the fake driver: one Plan-mode turn explains
//! every node, one more asks for what it left out, both say what they cost, and
//! neither is paid for twice.

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::{COST_MICROS, Fixture, USAGE_TOKENS, call, start_agent};

/// How the daemon's question starts.
pub const WORDS_PROMPT_START: &str = "You are explaining the work you just did";

/// How its second question starts.
pub const AGAIN_PROMPT_START: &str = "Some parts of the work you just did";

/// What the fake driver answers to the second: one of two parts, so that one
/// stays without a text.
pub fn answer_again(prompt: &str) -> String {
    assert!(!prompt.contains("answer in src/lib.rs"), "{prompt}");
    assert!(prompt.contains("1: left in src/lib.rs"), "{prompt}");
    assert!(prompt.contains("2: silent in src/lib.rs"), "{prompt}");
    "1: Left out at first.".to_owned()
}

/// What the fake driver answers to the first.
pub fn answer(mode: &Value) -> String {
    let mode = mode.as_str().unwrap_or_default();
    format!(
        "1: In {mode} mode.\n2: Now 43.\n9: Nobody asked.\n\
         When: You ask\nStep 2: It says 43\nStep 3: It tests that"
    )
}

pub fn the_agent_explains_every_node_once(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let ask = |sup: &Supervisor, head: &str, kept_only: bool| {
        let params = json!({
            "repoPath": fx.repo, "id": id, "base": "b", "head": head, "keptOnly": kept_only,
            "nodes": [
                { "id": "summary", "title": "Walkthrough", "path": null },
                { "id": "sym:answer", "title": "answer", "path": "src/lib.rs" },
            ],
        });
        call(sup, "review/words", &params).unwrap()
    };
    let nothing = json!({ "words": {}, "paths": [], "turnUsage": null });
    assert_eq!(
        ask(&sup, "h", true),
        nothing,
        "asking what was kept is free"
    );

    let words = json!({ "summary": "In plan mode.", "sym:answer": "Now 43." });
    let first = ask(&sup, "h", false);
    assert_eq!(first["words"], words);
    let steps = json!([{ "title": "It says 43", "nodes": ["sym:answer"] }]);
    let paths = json!([{ "title": "You ask", "steps": steps }]);
    assert_eq!(first["paths"], paths);
    assert_eq!(first["turnUsage"]["tokens"], USAGE_TOKENS);
    assert_eq!(first["turnUsage"]["costMicros"], COST_MICROS);

    let kept = json!({ "words": words, "paths": paths, "turnUsage": null });
    assert_eq!(ask(&sup, "h", false), kept);
    assert_eq!(ask(&sup, "h", true), kept);
    assert_eq!(ask(&sup, "other", true), nothing);
    let stop = json!({ "repoPath": fx.repo, "id": id });
    call(&sup, "agent/stop", &stop).unwrap();

    // The next daemon has no agent yet, only its saved chat.
    let next = fx.supervisor(&std::env::current_exe().unwrap());
    assert_eq!(ask(&next, "h", false), kept);
    let listed = |sup: &Supervisor| {
        let list = call(sup, "agent/list", &Value::Null).unwrap();
        list["agents"].as_array().unwrap().len()
    };
    assert_eq!(listed(&next), 0, "what was kept needs no agent");
    assert_eq!(ask(&next, "later", false)["words"], words);
    call(&next, "agent/stop", &stop).unwrap();
    what_is_left_out_is_asked_once_more(fx);
    println!("test the_agent_explains_every_node_once ... ok");
}

fn what_is_left_out_is_asked_once_more(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let node = |name: &str| json!({ "id": name, "title": name, "path": "src/lib.rs" });
    let params = json!({
        "repoPath": fx.repo, "id": id, "base": "b", "head": "h",
        "nodes": [node("whole"), node("answer"), node("left"), node("silent")],
    });
    let words = json!({
        "whole": "In plan mode.", "answer": "Now 43.", "left": "Left out at first.",
    });
    let first = call(&sup, "review/words", &params).unwrap();
    assert_eq!(first["words"], words);
    assert_eq!(first["turnUsage"]["tokens"], 2 * USAGE_TOKENS);
    assert_eq!(first["turnUsage"]["costMicros"], 2 * COST_MICROS);
    // The part that still has no text is not asked about a third time.
    let steps = json!([
        { "title": "It says 43", "nodes": ["answer"] },
        { "title": "It tests that", "nodes": ["left"] },
    ]);
    let paths = json!([{ "title": "You ask", "steps": steps }]);
    let kept = json!({ "words": words, "paths": paths, "turnUsage": null });
    assert_eq!(call(&sup, "review/words", &params).unwrap(), kept);
    let stop = json!({ "repoPath": fx.repo, "id": id });
    call(&sup, "agent/stop", &stop).unwrap();
}
