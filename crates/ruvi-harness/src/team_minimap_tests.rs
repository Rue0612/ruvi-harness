use super::*;

/// A goal of the project `root` with `tasks` tasks, of the team `area`.
fn goal(id: &str, root: &str, state: &str, areas: &[&str], tasks: usize) -> Value {
    let areas: Vec<_> = areas
        .iter()
        .map(|id| json!({ "id": id, "place": 1 }))
        .collect();
    let task = |n: usize| {
        let agent = (n == 0).then(|| format!("agent-{id}"));
        json!({ "id": format!("task-{n}"), "goal": "g", "state": "ready", "agent": agent })
    };
    let tasks: Vec<_> = (0..tasks).map(task).collect();
    json!({ "id": id, "name": format!("Goal {id}"), "repoRoot": root, "state": state,
        "done": 0, "areas": areas, "tasks": tasks })
}

fn teams(goals: &[Value]) -> Teams {
    let area = |id: &str| json!({ "repoRoot": "/ruvi", "id": id, "name": id, "place": 1 });
    let areas = [area("servers"), area("screen")];
    serde_json::from_value(json!({ "areas": areas, "goals": goals })).unwrap()
}

/// The minimap of the first agent of the first goal.
fn map(goals: &[Value]) -> Option<Value> {
    let teams = teams(goals);
    minimap(&teams, &teams.goals[0], &teams.goals[0].tasks[0])
}

fn titles(map: &Value) -> Vec<(&str, Option<&str>)> {
    let nodes = map["nodes"].as_array().unwrap().iter();
    nodes
        .map(|node| (node["title"].as_str().unwrap(), node["group"].as_str()))
        .collect()
}

#[test]
fn it_has_the_goals_of_the_project_and_their_agents() {
    let map = map(&[
        goal("a", "/ruvi", "running", &["servers"], 2),
        goal("b", "/ruvi", "running", &["servers", "screen"], 1),
        goal("c", "/ruvi", "done", &["screen"], 2),
        goal("d", "/other", "running", &[], 2),
    ]);
    let map = map.unwrap();
    let servers = Some("servers");
    let expected = [
        ("ruvi", None),
        ("Goal a", servers),
        ("agent-a", servers),
        ("task-1", servers),
        // Of two teams, so of the project's own map.
        ("Goal b", None),
    ];
    assert_eq!(titles(&map), expected);
    assert_eq!(map["active"], "w/a/task-0");
    assert_eq!(
        map["edges"][1],
        json!({ "from": "g/a", "to": "w/a/task-0" })
    );
}

#[test]
fn a_project_that_is_too_big_shows_only_the_goal() {
    let goals = [
        goal("a", "/ruvi", "running", &["servers"], 3),
        goal("b", "/ruvi", "running", &["screen"], 60),
    ];
    assert_eq!(map(&goals).unwrap()["nodes"].as_array().unwrap().len(), 5);
    let huge = [goal("a", "/ruvi", "running", &["servers"], 63)];
    assert_eq!(map(&huge), None);
}
