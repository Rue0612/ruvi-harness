//! Unit tests for `team_map_cards::names` status symbol prefixes and truncation.

use serde_json::json;

use super::*;
use crate::agents_map_cards::{INFO, MAX_TEXT, MUTED, WARN};
use crate::team_list::Goal;

fn goal_with_tasks(tasks: &[Value]) -> Goal {
    serde_json::from_value(json!({
        "id": "g1",
        "name": "Goal",
        "repoRoot": "/p/ruvi",
        "state": "running",
        "paused": null,
        "done": 0,
        "total": tasks.len(),
        "running": 0,
        "tokens": 0,
        "maxTokens": null,
        "areas": [],
        "place": null,
        "tasks": tasks,
    }))
    .unwrap()
}

fn task(id: &str, state: &str, agent: Option<&str>, area: Option<&str>) -> Value {
    json!({
        "id": id,
        "goal": format!("Do {id}"),
        "state": state,
        "owns": [],
        "agent": agent,
        "area": area,
    })
}

#[test]
fn names_prefixes_working_and_waiting_agents_with_symbols() {
    let goal = goal_with_tasks(&[
        task("t1", "working", Some("claude-1"), Some("ui")),
        task("t2", "needs_review", Some("claude-2"), Some("ui")),
    ]);
    let spans = names(&goal, Some("ui"));
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0]["text"], "● claude-1 ");
    assert_eq!(spans[0]["style"], INFO);
    assert_eq!(spans[1]["text"], "▲ claude-2 ");
    assert_eq!(spans[1]["style"], WARN);
}

#[test]
fn names_prefixes_needs_yes_with_waiting_symbol_and_skips_inactive() {
    let goal = goal_with_tasks(&[
        task("t0", "done", Some("claude-0"), None),
        task("t1", "needs_yes", Some("claude-yes"), None),
        task("t2", "waiting", Some("claude-wait"), None),
        task("t3", "stuck", Some("claude-stuck"), None),
    ]);
    let spans = names(&goal, None);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0]["text"], "▲ claude-yes ");
    assert_eq!(spans[0]["style"], WARN);
}

#[test]
fn names_respects_count_cap_and_narrow_text_truncation() {
    let long_agent = "a".repeat(MAX_TEXT + 20);
    let goal = goal_with_tasks(&[
        task("t1", "needs_review", Some(&long_agent), None),
        task("t2", "working", Some("claude-2"), None),
        task("t3", "working", Some("claude-3"), None),
    ]);
    let spans = names(&goal, None);
    assert_eq!(spans.len(), 3);
    let first = spans[0]["text"].as_str().unwrap();
    assert!(first.starts_with("▲ "), "{first:?}");
    assert!(first.chars().count() <= MAX_TEXT, "len={}", first.len());
    assert_eq!(spans[0]["style"], WARN);
    assert_eq!(spans[1]["text"], "● claude-2 ");
    assert_eq!(spans[1]["style"], INFO);
    assert_eq!(spans[2]["text"], "+1");
    assert_eq!(spans[2]["style"], MUTED);
}
