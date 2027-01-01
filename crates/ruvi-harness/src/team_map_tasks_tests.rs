//! What the cards of a goal's tasks say.

use super::*;
use crate::agents_map_cards::{OPEN, WARN};

/// Works of two goals that pass alone: both cards say it, and the goals' on
/// the board too.
#[test]
fn works_that_fail_together_say_so_on_both_cards() {
    let clash =
        |name: &str, why: &str| json!({ "goal": name, "name": name, "task": "t", "why": why });
    let review = |id: &str, clashes: Value| {
        let more = json!({ "agent": format!("c-{id}"), "tokens": 900, "clashes": clashes });
        task(id, "needs_review", None, more)
    };
    let small = vec![review("small", json!([clash("langs", "fails")]))];
    let twice = json!([
        clash("small", "fails"),
        clash("small", "fails"),
        clash("fast", "fails")
    ]);
    let langs = vec![
        review("go", twice),
        review("lua", json!([clash("fast", "same_code")])),
        review("zig", json!([])),
    ];
    let goals = json!([
        goal("small", "running", &[], small),
        goal("langs", "running", &[], langs)
    ]);
    let teams = serde_json::from_value(json!({ "goals": goals, "areas": [] })).unwrap();
    let map = draw(&teams, &agents(&[]));
    let says = |named: &str| lines(card(&map, None, named));
    let small = [
        "Task: small",
        "Needs you: review its work",
        "Fails with: langs",
        "900 tokens",
    ];
    assert_eq!(says("AGENT c-small"), small);
    let small = card(&map, None, "AGENT c-small");
    assert_eq!(small["card"]["lines"][2][1]["style"], WARN);
    assert_eq!(small["actions"][0]["id"], OPEN);
    assert_eq!(says("GOAL langs")[2], "Fails with: small +1");
    assert_eq!(says("AGENT c-go")[2], "Fails with: small +1");
    assert_eq!(says("AGENT c-lua")[2], "Same code as: fast");
    assert_eq!(says("AGENT c-zig")[2], "900 tokens");
}

#[test]
fn a_task_that_waits_for_its_turn_says_for_whom() {
    let other = |name: &str| json!({ "goal": name, "name": name });
    let next = |id: &str, others: Value| task(id, "next", None, json!({ "waitsFor": others }));
    let long = "A very long name of a goal, ".repeat(4);
    let tasks = vec![
        next("go", json!([other("small")])),
        next(
            "lua",
            json!([other("small"), other("fast"), other("langs")]),
        ),
        next("zig", json!([])),
        next("c", json!([other(&long)])),
    ];
    let goals = json!([goal("new", "waiting", &[], tasks)]);
    let teams = serde_json::from_value(json!({ "goals": goals, "areas": [] })).unwrap();
    let map = draw(&teams, &agents(&[]));
    let new = card(&map, None, "GOAL new");
    assert_eq!(lines(new)[0], " 0 of 4  4 next");
    let said: Vec<_> = map.steps[new["id"].as_str().unwrap()].lines().collect();
    let all = [
        "next: go. Waits for: small",
        "next: lua. Waits for: small +2",
        "next: zig. Next in line",
    ];
    assert_eq!(said[1..4], all);
    assert!(said[4].starts_with("next: c. Waits for: A very long name"));
}
