//! What the card of an agent offers, and says while it is paused.

use super::tests::{agents, draw, goal, on, opens, task};
use super::*;
use crate::team_map_cards::{GO_ON_AGENT, PAUSE_AGENT, REPLACE, STOP_AGENT, WRITE};

/// The card of the task in `state`, in a goal of two that is `goal_state`:
/// its lines, its word and its actions with their keys.
fn card(goal_state: &str, state: &str, more: Value, runs: &[&str]) -> (Vec<String>, String, Value) {
    let tasks = vec![
        task("lua", state, None, more),
        // Cards are found by their name, and two "none yet" are one.
        task("go", "done", None, json!({ "agent": "c-9" })),
    ];
    let goal = goal("langs", goal_state, &[], tasks);
    let teams = serde_json::from_value(json!({ "goals": [goal], "areas": [] })).unwrap();
    let map = draw(&teams, &agents(runs), &mut Places::default());
    let project = on(&map, None);
    let langs = on(&map, Some(opens(&project, "GOAL langs")));
    let (_, lines, node) = langs
        .values()
        .find(|(_, lines, _)| lines.iter().any(|line| line == "Task: lua"))
        .unwrap();
    let word = node["card"]["status"]["text"].as_str().unwrap();
    (lines.clone(), word.to_owned(), node["actions"].clone())
}

/// The key of the action `id`.
fn key<'a>(actions: &'a Value, id: &str) -> Option<&'a str> {
    let mut all = actions.as_array().unwrap().iter();
    all.find(|action| action["id"] == id)?["key"].as_str()
}

#[test]
fn an_agent_at_work_can_be_paused_stopped_and_replaced() {
    for state in ["working", "joining", "needs_yes", "next"] {
        let (_, _, actions) = card("running", state, json!({ "agent": "c-1" }), &["c-1"]);
        assert_eq!(key(&actions, PAUSE_AGENT), Some("p"), "{state}");
        assert_eq!(key(&actions, GO_ON_AGENT), None, "{state}");
        assert_eq!(key(&actions, STOP_AGENT), Some("x"), "{state}");
        assert_eq!(key(&actions, REPLACE), Some("t"), "{state}");
    }
}

#[test]
fn a_task_without_an_agent_at_work_has_none_of_it() {
    let done = json!({ "agent": "c-1" });
    for (state, more) in [
        ("next", json!({})),
        ("needs_review", done.clone()),
        ("done", done),
        ("stuck", json!({})),
    ] {
        let (_, _, actions) = card("running", state, more, &[]);
        for id in [PAUSE_AGENT, GO_ON_AGENT, STOP_AGENT, REPLACE] {
            assert_eq!(key(&actions, id), None, "{state} {id}");
        }
    }
}

#[test]
fn a_paused_agent_says_so_and_goes_on_with_the_same_key() {
    let paused = json!({ "agent": "c-1", "paused": true });
    let (lines, word, actions) = card("running", "working", paused.clone(), &["c-1"]);
    assert_eq!(
        (&*lines[1], &*word),
        ("Pauses when its turn ends", "working")
    );
    assert_eq!(key(&actions, PAUSE_AGENT), None);
    assert_eq!(key(&actions, GO_ON_AGENT), Some("p"));
    assert_eq!(key(&actions, STOP_AGENT), Some("x"));

    let (lines, word, _) = card("running", "working", paused, &[]);
    assert_eq!((&*lines[1], &*word), ("You paused it", "paused"));
    // Its agent closed meanwhile: no new one opens before the user goes on.
    let (lines, word, actions) = card("running", "paused", json!({ "paused": true }), &[]);
    assert_eq!((&*lines[1], &*word), ("You paused it", "paused"));
    assert_eq!(key(&actions, GO_ON_AGENT), Some("p"));
    assert_eq!(key(&actions, STOP_AGENT), None);
}

#[test]
fn only_a_goal_that_runs_takes_a_text_for_its_agents() {
    for (state, wanted) in [
        ("running", Some("w")),
        ("paused", Some("w")),
        ("done", None),
    ] {
        let (_, _, actions) = card(state, "working", json!({ "agent": "c-1" }), &["c-1"]);
        assert_eq!(key(&actions, WRITE), wanted, "{state}");
        let all = actions.as_array().unwrap();
        let write = all.iter().find(|action| action["id"] == WRITE);
        assert!(write.is_none_or(|it| it["input"] == true && it["section"].is_string()));
    }
}

#[test]
fn a_task_that_the_user_stopped_does_not_say_that_agents_gave_up() {
    let gave_up = json!({ "agent": "c-1", "why": "limit" });
    let stopped = json!({ "agent": "c-2", "why": "stopped" });
    let more = json!({ "closed": [gave_up, stopped] });
    let (lines, word, _) = card("running", "stuck", more, &[]);
    assert_eq!((&*lines[1], &*word), ("You stopped its agent", "stuck"));
    assert_eq!(lines[2], "Needs you: decide");
}
