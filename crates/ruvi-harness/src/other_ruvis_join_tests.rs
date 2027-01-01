//! What the other Ruvis say, on the map and in the pending list.

use std::path::Path;

use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use super::*;
use crate::agents_map_cards::{Cards, OPEN, cards};
use crate::other_ruvis_said::Agent;
use crate::roadmap_cards::Plan;

fn there(agents: &[(&str, State)], pending: &[Waits]) -> There {
    let agents = agents.iter().map(|(id, state)| Agent {
        id: (*id).to_owned(),
        state: *state,
        task: Some("Do it".to_owned()),
        now: Some("Bash: ls".to_owned()),
        goal: None,
        team: None,
    });
    There {
        agents: agents.collect(),
        pending: pending.to_vec(),
        ..There::default()
    }
}

fn waits(agent: Option<&str>, text: &str) -> Waits {
    Waits {
        kind: Kind::Permission,
        text: text.to_owned(),
        place: agent.unwrap_or("Servers").to_owned(),
        agent: agent.map(str::to_owned),
        goal: None,
    }
}

fn others(project: &str, there: There) -> Others {
    Others::from([(project.into(), there)])
}

fn running(goals: &Value) -> Running {
    let agent = |project: &str, id: &str| {
        json!({ "id": id, "backend": "claude", "repoRoot": project, "state": "idle",
            "worktree": format!("/wt{project}/{id}"), "task": null, "now": null })
    };
    serde_json::from_value(json!({
        "agents": [agent("/p/own", "c-1"), agent("/p/far", "fake")], "seen": 1, "goals": goals,
    }))
    .unwrap()
}

fn map(running: &Running) -> Cards {
    let (keys, needs) = (KeysConfig::default(), HashMap::new());
    let own = Some(Path::new("/p/own"));
    cards(running, &Plan::default(), &needs, own, &keys)
}

fn card<'a>(map: &'a Cards, title: &str) -> &'a Value {
    let mut nodes = map.nodes.iter();
    // An agent has the name of what it does, and says its own.
    let is_it =
        |node: &&Value| node["title"] == title || node["card"]["lines"][0][0]["text"] == title;
    nodes.find(is_it).unwrap()
}

fn actions(card: &Value) -> Vec<&str> {
    let actions = card["actions"].as_array().into_iter().flatten();
    actions.map(|a| a["id"].as_str().unwrap()).collect()
}

/// Its keys work only in its own Ruvi, on both kinds of map. What this
/// Ruvi's daemon says about that project doesn't count.
#[test]
fn an_agent_of_another_ruvi_has_a_card_without_the_keys() {
    let goal = json!([{ "id": "g-1", "name": "Languages", "repoRoot": "/p/own", "state": "running",
        "done": 0, "tasks": [{ "id": "go", "goal": "g", "state": "ready" }] }]);
    for goals in [json!([]), goal] {
        let mut running = running(&goals);
        let there = there(&[("d-1", State::Waiting)], &[]);
        join(&mut running, others("/p/far", there));
        let map = map(&running);
        assert!(
            map.nodes
                .iter()
                .all(|node| node["card"]["lines"][0][0]["text"] != "fake")
        );
        let far = card(&map, "d-1");
        assert_eq!(actions(far), [OPEN]);
        assert_eq!(far["card"]["lines"][1][0]["text"], "Needs you: Bash: ls");
        assert_eq!(actions(card(&map, "far")), [""; 0]);
        assert!(actions(card(&map, "c-1")).contains(&"model"));
        assert!(actions(card(&map, "own")).contains(&"new"));
        let shown = map.there[far["id"].as_str().unwrap()].to_string();
        assert_eq!(shown, "d-1 waits in the Ruvi of `far`: answer it there");
        assert_eq!(map.there.len(), 1, "not those of this Ruvi");
    }
}

/// An open project is on the map before it has an agent.
#[test]
fn an_idle_project_of_another_ruvi_has_a_card() {
    let mut running = running(&json!([]));
    join(&mut running, others("/p/far", there(&[], &[])));
    let map = map(&running);
    let text = &card(&map, "far")["card"]["lines"][0][0]["text"];
    assert_eq!(text, "no agents yet");
    assert_eq!(map.summary[0]["text"], "2 projects");
}

#[test]
fn what_waits_elsewhere_is_listed_with_its_project() {
    let all = [
        waits(Some("d-1"), "Run `ls`?"),
        waits(None, "Plan"),
        waits(None, "Plan"),
    ];
    let list = pending(&others("/p/far", there(&[("d-1", State::Waiting)], &all)));
    let shown: Vec<_> = list
        .iter()
        .map(|(item, on)| (&*item.kind, &*item.text, &*item.place, on.to_string()))
        .collect();
    let agent = "d-1 waits in the Ruvi of `far`: answer it there".to_owned();
    let plan = "This waits in the Ruvi of `far`: answer it there".to_owned();
    assert_eq!(
        shown,
        [
            ("permission", "Run `ls`?", "far · d-1", agent),
            ("permission", "Plan", "far · Servers", plan),
        ],
        "and the same thing once: Ruvi takes each id once"
    );
}

/// The window says all that waits in its project, whatever chats it shows.
#[test]
fn a_ruvi_says_its_own_agents_and_what_waits() {
    let mut running = running(&json!([]));
    running.agents[0] = serde_json::from_value(json!({
        "id": "c-1", "repoRoot": "/p/own", "worktree": "/wt/c-1", "state": "working",
        "task": "Do it", "now": "Read: Read /wt/c-1/src/a.rs" }))
    .unwrap();
    let own = Path::new("/p/own");
    let said = said(
        Some(own),
        &running.agents,
        &running.teams,
        &HashMap::new(),
        Vec::new(),
    );
    let ids: Vec<_> = said.agents.iter().map(|a| &*a.id).collect();
    assert_eq!(ids, ["c-1"], "no other project's, whatever its daemon says");
    assert_eq!(said.agents[0].now.as_deref(), Some("Read src/a.rs"));
    assert_eq!(said.pending, []);

    let needs = HashMap::from([((own.to_owned(), "c-1".to_owned()), "review 4".to_owned())]);
    let said = super::said(
        Some(own),
        &running.agents,
        &running.teams,
        &needs,
        Vec::new(),
    );
    assert_eq!(said.agents[0].state, State::Waiting);
    assert_eq!(said.pending[0].kind, Kind::Review);
    assert_eq!(said.pending[0].agent.as_deref(), Some("c-1"));

    let known = vec![waits(Some("c-1"), "Its work to review")];
    let said = super::said(
        Some(own),
        &running.agents,
        &running.teams,
        &needs,
        known.clone(),
    );
    assert_eq!(said.pending, known, "once, in the words of its team");
}

fn task(id: &str, state: &str, area: Option<&str>, agent: Option<&str>) -> Value {
    json!({ "id": id, "goal": "the text of its plan", "state": state, "area": area,
        "agent": agent, "owns": ["src/secret.rs"], "tokens": 5 })
}

fn goal(id: &str, state: &str, areas: &[&str], tasks: &[Value]) -> Value {
    let areas = areas.iter().map(|id| json!({ "id": id, "place": 1 }));
    let done = tasks.iter().filter(|task| task["state"] == "done").count();
    json!({ "id": id, "name": "Languages", "repoRoot": "/p/own", "state": state, "done": done,
        "paused": "why it waits", "tokens": 7, "areas": areas.collect::<Vec<_>>(),
        "tasks": tasks })
}

/// A project with two teams that share a goal.
fn with_teams() -> Running {
    let mut far = goal("goal-9", "running", &[], &[]);
    far["repoRoot"] = json!("/p/far");
    let tasks = [
        task("go", "done", Some("area-1"), None),
        task("lua", "working", Some("area-2"), Some("c-1")),
        task("c", "needs_review", None, Some("c-2")),
        task("zig", "waiting", Some("area-1"), None),
        task("nim", "next", Some("area-1"), None),
        task("php", "left_out", Some("area-1"), None),
    ];
    let goals = [
        goal("goal-1", "running", &["area-1", "area-2"], &tasks),
        goal(
            "goal-2",
            "draft",
            &["area-2"],
            &[task("one", "draft", None, Some("c-3"))],
        ),
        far,
    ];
    let area = |project: &str, id: &str, name: &str| {
        json!({ "repoRoot": project, "id": id, "name": name, "paths": ["src/secret"],
            "place": 1 })
    };
    let mut shared = area("/p/own", "area-2", "Tests");
    shared["with"] = json!({ "project": "ruvi-00ff", "team": null });
    let agent = |id: &str| {
        json!({ "id": id, "repoRoot": "/p/own", "worktree": "/wt", "state": "working",
            "task": null, "now": null })
    };
    serde_json::from_value(json!({
        "agents": [agent("c-1"), agent("c-2"), agent("c-3"), agent("c-4")], "seen": 1,
        "goals": goals,
        "areas": [area("/p/own", "area-1", "Servers"), shared,
            area("/p/far", "area-1", "Far")],
    }))
    .unwrap()
}

#[test]
fn a_ruvi_says_its_own_teams_and_goals() {
    let own = Some(Path::new("/p/own"));
    let running = with_teams();
    let said = said(
        own,
        &running.agents,
        &running.teams,
        &HashMap::new(),
        Vec::new(),
    );
    let teams: Vec<_> = said.teams.iter().map(|t| (&*t.id, &*t.name)).collect();
    assert_eq!(teams, [("area-1", "Servers"), ("area-2", "Tests")]);
    let with = said.teams[1].with.as_ref().map(|with| &*with.project);
    assert_eq!((&said.teams[0].with, with), (&None, Some("ruvi-00ff")));
    let ids: Vec<_> = said.goals.iter().map(|goal| &*goal.id).collect();
    assert_eq!(ids, ["goal-1", "goal-2"], "no other project's");
    let goal = &said.goals[0];
    assert_eq!((&*goal.name, goal.state), ("Languages", GoalIs::Running));
    assert_eq!((goal.done, goal.next, goal.total), (1, 2, 5));
    assert_eq!(goal.teams, ["area-1", "area-2"]);
    assert_eq!(said.goals[1].state, GoalIs::Draft);

    let its = |id: &str| {
        let agent = said.agents.iter().find(|agent| agent.id == id).unwrap();
        (agent.goal.as_deref(), agent.team.as_deref())
    };
    assert_eq!(its("c-1"), (Some("goal-1"), Some("area-2")));
    assert_eq!(its("c-2"), (Some("goal-1"), None), "its goal has two teams");
    assert_eq!(its("c-3"), (Some("goal-2"), Some("area-2")));
    assert_eq!(its("c-4"), (None, None));
}

/// As on its own map: an agent that waits may have ended, and the first
/// message to one of a team is the harness's, not the user's.
#[test]
fn a_ruvi_says_who_does_each_task_of_a_team() {
    let own = Some(Path::new("/p/own"));
    let mut running = with_teams();
    running.agents.retain(|agent| agent.id != "c-2");
    let text = "You are one agent of a team. Write src/secret.rs";
    running.agents[0] = serde_json::from_value(json!({ "id": "c-1", "repoRoot": "/p/own",
        "worktree": "/wt", "state": "working", "task": text, "now": null }))
    .unwrap();
    let (agents, teams) = (&running.agents, &running.teams);
    let said = said(own, agents, teams, &HashMap::new(), Vec::new());
    let of = |id: &str| {
        let agent = said.agents.iter().find(|agent| agent.id == id).unwrap();
        (agent.state, agent.task.as_deref(), agent.goal.as_deref())
    };
    assert_eq!(of("c-1"), (State::Working, Some("lua"), Some("goal-1")));
    assert_eq!(of("c-2"), (State::Waiting, Some("c"), Some("goal-1")));
    assert_eq!(said.agents.len(), 4, "each once");
}

/// What a project keeps for itself (harness decision `0143`).
#[test]
fn a_ruvi_never_says_its_plans() {
    let own = Some(Path::new("/p/own"));
    let running = with_teams();
    let said = said(
        own,
        &running.agents,
        &running.teams,
        &HashMap::new(),
        Vec::new(),
    );
    let line = String::from_utf8(said.line().unwrap()).unwrap();
    for secret in [
        "zig",
        "the text of its plan",
        "secret",
        "why it waits",
        "okens",
    ] {
        assert!(!line.contains(secret), "{secret}: {line}");
    }
}

#[test]
fn what_waits_says_its_goal() {
    let own = Path::new("/p/own");
    let needs = HashMap::from([((own.to_owned(), "c-1".to_owned()), "review 4".to_owned())]);
    let mut plan = waits(None, "Hints: 1 task to approve");
    plan.goal = Some("goal-2".to_owned());
    let known = vec![
        plan,
        waits(Some("c-2"), "Allow?"),
        waits(Some("c-4"), "Allow?"),
    ];
    let running = with_teams();
    let said = said(Some(own), &running.agents, &running.teams, &needs, known);
    let goals: Vec<_> = said.pending.iter().map(|w| w.goal.as_deref()).collect();
    assert_eq!(
        goals,
        [Some("goal-2"), Some("goal-1"), None, Some("goal-1")]
    );
}

/// Only finished ones are left out, and the others keep their order.
#[test]
fn of_too_many_goals_those_that_go_on_are_said() {
    let id = |n: usize| format!("goal-{n}");
    let mut running = with_teams();
    let goals = (0..=MOST_THINGS).map(|n| {
        let state = if n == 5 { "done" } else { "running" };
        serde_json::from_value(goal(&id(n), state, &[], &[])).unwrap()
    });
    running.teams.goals = goals.collect();
    let own = Some(Path::new("/p/own"));
    let said = said(
        own,
        &running.agents,
        &running.teams,
        &HashMap::new(),
        Vec::new(),
    );
    let ids: Vec<_> = said.goals.iter().map(|goal| goal.id.clone()).collect();
    let left = (0..=MOST_THINGS).filter(|n| *n != 5).map(id);
    assert_eq!(ids, left.collect::<Vec<_>>());
}

/// A daemon that lists too many can neither hold up the plugin nor push out
/// what waits.
#[test]
fn of_too_many_agents_those_that_wait_are_said() {
    let agent = |n: usize| {
        let state = if n > 50_000 { "waiting" } else { "idle" };
        json!({ "id": format!("c-{n}"), "repoRoot": "/p", "worktree": "/w", "state": state,
            "task": null, "now": null })
    };
    let agents: Vec<OnMap> = (1..=100_000)
        .map(|n| serde_json::from_value(agent(n)).unwrap())
        .collect();
    let start = std::time::Instant::now();
    let said = said(
        Some(Path::new("/p")),
        &agents,
        &Teams::default(),
        &HashMap::new(),
        Vec::new(),
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(said.agents.len(), MOST_THINGS);
    assert!(
        said.agents
            .iter()
            .all(|agent| agent.state == State::Waiting)
    );
    assert_eq!(said.pending.len(), MOST_THINGS);
}
