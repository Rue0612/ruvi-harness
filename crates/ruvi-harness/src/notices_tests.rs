use ruvi_plugin_sdk::protocol::UiPendingItem;
use serde_json::Value;

use super::*;
use crate::team_list::OnTeam;

fn teams(state: &str, failed: usize) -> Teams {
    let task = json!({ "id": "lua", "goal": "g", "state": "working", "failed": failed });
    let goal = |id: &str, root: &str| {
        json!({ "id": id, "name": "Languages", "repoRoot": root, "state": state, "done": 0,
            "tasks": [task] })
    };
    let told: Value = json!({ "goals": [goal("g-1", "/p"), goal("g-2", "/other")] });
    serde_json::from_value(told).unwrap()
}

fn waits(teams: &Teams, id: &str, kind: &str) -> Waits {
    Waits {
        item: UiPendingItem {
            id: id.to_owned(),
            kind: kind.to_owned(),
            text: format!("{id} waits"),
            place: String::new(),
        },
        about: OnTeam::of(&teams.goals[0], None),
        hash: None,
        plan: None,
    }
}

fn texts(happened: &Happened, saved: Saved) -> Vec<String> {
    let messages = happened.messages(saved).into_iter();
    messages.map(|(_, text)| text).collect()
}

#[test]
fn only_what_is_new_is_told_and_once() {
    let (root, all) = (Path::new("/p"), Saved::default());
    let mut told = Told::default();
    let running = teams("running", 0);
    let old = waits(&running, "old", "review");
    let first = told.take(&running, root, vec![old.clone()]);
    assert!(first.is_empty(), "the user could see it already");

    let now = vec![
        old,
        waits(&running, "a", "review"),
        waits(&running, "b", "stuck"),
        waits(&running, "c", "plan"),
    ];
    let new = told.take(&running, root, now.clone());
    assert_eq!(texts(&new, all), ["a waits (and 1 more)", "c waits"]);
    assert!(told.take(&running, root, now).is_empty());

    // The goal of the other project is for its own Ruvi.
    let done = told.take(&teams("done", 0), root, Vec::new());
    assert_eq!(texts(&done, all), ["Languages: done"]);
}

#[test]
fn a_failing_test_is_told_once_at_the_chosen_try() {
    let root = Path::new("/p");
    let mut told = Told::default();
    let mut seen = Vec::new();
    // Some changes are missed, and a new agent of the user starts at 0.
    for failed in [0, 2, 4, 5, 0, 3] {
        let new = told.take(&teams("running", failed), root, Vec::new());
        seen.push(texts(&new, Saved::default()));
    }
    let four = vec!["lua: its test failed 4 times".to_owned()];
    let three = vec!["lua: its test failed 3 times".to_owned()];
    assert_eq!(seen, [vec![], vec![], four, vec![], vec![], three]);
}

#[test]
fn what_is_off_is_not_told() {
    let running = teams("running", 0);
    let mut told = Told::default();
    told.take(&running, Path::new("/p"), Vec::new());
    let now = vec![waits(&running, "a", "review"), waits(&running, "c", "plan")];
    let new = told.take(&teams("done", 9), Path::new("/p"), now);
    assert_eq!(texts(&new, Saved::default()).len(), 4);
    let off = Saved {
        needs_you: false,
        plan: false,
        done: false,
        failing: None,
    };
    assert_eq!(texts(&new, off), [""; 0]);
}
