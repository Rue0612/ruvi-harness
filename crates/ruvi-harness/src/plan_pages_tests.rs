//! What each page says, and that nothing of a plan is cut off.

use serde_json::{Value, json};

use super::*;

pub fn plan() -> Value {
    let task = |id: &str, more: Value| {
        let mut task = json!({ "id": id, "goal": format!("Do {id}"), "size": "small",
            "owns": [format!("src/{id}.rs")], "provides": [], "needs": [], "after": [],
            "test": { "file": format!("tests/{id}.rs"), "name": format!("{id}_works"),
                "code": "fn t() {\n    ok();\n}" },
            "span": [0, 2], "hash": format!("h-{id}") });
        if let Value::Object(more) = more {
            task.as_object_mut().unwrap().extend(more);
        }
        task
    };
    json!({ "goal": "Inline hints", "conventions": ["No new crates"],
        "contracts": [{ "name": "HintList", "item": "src/ask.rs::HintList",
            "signature": "pub struct HintList;" }],
        "tasks": [task("ask", json!({ "provides": ["HintList"] })),
            task("keep", json!({ "needs": ["HintList"] })),
            task("key", json!({ "after": ["keep"], "span": [2, 4] }))],
        "atOnce": 2, "text": "", "hash": "h", "pageHash": "h-plan" })
}

fn read(plan: &Plan, page: usize) -> Vec<String> {
    let line = |line: Line| line.into_iter().map(|span| span.text).collect();
    plan.lines(page).into_iter().map(line).collect()
}

#[test]
fn the_first_page_is_what_every_agent_shares() {
    let plan: Plan = serde_json::from_value(plan()).unwrap();
    let bar = |from: usize, long: usize| " ".repeat(from) + &FULL.repeat(long);
    assert_eq!(
        read(&plan, 0),
        [
            "GOAL",
            "Inline hints",
            "",
            "RULES FOR EVERY AGENT",
            "1 No new crates",
            "",
            "CONTRACTS",
            "HintList",
            "  in         src/ask.rs::HintList",
            "  pub struct HintList;",
            "  written by ask",
            "  used by    keep",
            "",
            "WHO RUNS WHEN   up to 2 agents at once",
            &format!("ask{}", bar(NAMES - 3, 18)),
            &format!("keep{}", bar(NAMES - 4, 18)),
            &format!("key{}", bar(NAMES - 3 + 18, 18)),
        ]
    );
}

#[test]
fn a_task_has_its_work_and_its_test() {
    let plan: Plan = serde_json::from_value(plan()).unwrap();
    assert_eq!(plan.page_of(Some("keep")), 2);
    assert_eq!(plan.page_of(None), 0);
    assert_eq!(plan.title(2), "keep  3 of 4");
    assert_eq!(plan.hash_of(2).unwrap(), "h-keep");
    assert_eq!(
        read(&plan, 2),
        [
            "keep",
            "small",
            "Do keep",
            "",
            "Only it changes   src/keep.rs",
            "Gives             nothing",
            "Uses              HintList from ask",
            "Waits for         nothing",
            "",
            "THE TEST THAT JUDGES IT   its agent never sees it",
            "keep_works in tests/keep.rs",
            "   1  fn t() {",
            "   2      ok();",
            "   3  }",
        ]
    );
}

/// What Ruvi would cut at the edge is what a hostile plan would hide.
#[test]
fn a_long_line_goes_on_in_the_next() {
    let words = "word ".repeat(40);
    let code = format!("    ok();{}remove_all();", " ".repeat(300));
    let wide = "字".repeat(100);
    for text in [&words, &code, &wide] {
        let lines = wrapped("   1  ", text, Style::Normal);
        let shown: String = lines.iter().map(|line| &*line[1].text).collect();
        assert_eq!(shown, *text);
        for line in lines {
            let all: usize = line.iter().map(|span| width(&span.text)).sum();
            assert!(all <= COLUMNS, "{line:?}");
        }
    }
}
