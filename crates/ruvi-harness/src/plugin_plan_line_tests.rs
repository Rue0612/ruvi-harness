//! What `<CR>` does on the line of a plan.

use serde_json::json;

use super::*;

fn goal(state: &str, tasks: &[(&str, &str)]) -> Goal {
    let tasks = tasks
        .iter()
        .map(|(id, state)| json!({ "id": id, "goal": "g", "state": state }));
    let goal = json!({ "id": "goal-1", "name": "n", "repoRoot": "/p", "state": state, "done": 0,
        "tasks": tasks.collect::<Vec<_>>() });
    serde_json::from_value(goal).unwrap()
}

#[test]
fn it_opens_what_waits_first() {
    let need =
        |goal: &Goal| first_need(goal).map(|(on, action)| (on.task.map(|task| task.id), action));
    let draft = goal("draft", &[("a", "draft")]);
    assert_eq!(need(&draft), Some((None, PLAN)));
    let stuck = goal(
        "running",
        &[("a", "needs_review"), ("b", "stuck"), ("c", "needs_yes")],
    );
    assert_eq!(need(&stuck), Some((Some("b".to_owned()), DECIDE)));
    let review = goal("running", &[("a", "needs_review")]);
    assert_eq!(need(&review), Some((Some("a".to_owned()), OPEN)));
    assert_eq!(need(&goal("running", &[("a", "working")])), None);
}
