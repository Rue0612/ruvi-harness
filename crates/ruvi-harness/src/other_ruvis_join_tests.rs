//! What the other Ruvis say, on the map and in the pending list.

use std::path::Path;

use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use super::*;
use crate::agents_map_cards::{Cards, OPEN, cards};
use crate::other_ruvis_said::Agent;
use crate::roadmap_cards::Plan;
use crate::team_places::Places;

fn there(agents: &[(&str, State)], pending: &[Waits]) -> There {
    let agents = agents.iter().map(|(id, state)| Agent {
        id: (*id).to_owned(),
        state: *state,
        task: Some("Do it".to_owned()),
        now: Some("Bash: ls".to_owned()),
    });
    There {
        agents: agents.collect(),
        pending: pending.to_vec(),
    }
}

fn waits(agent: Option<&str>, text: &str) -> Waits {
    Waits {
        kind: Kind::Permission,
        text: text.to_owned(),
        place: agent.unwrap_or("Servers").to_owned(),
        agent: agent.map(str::to_owned),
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
    cards(
        running,
        &Plan::default(),
        &needs,
        own,
        &keys,
        &mut Places::default(),
    )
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
        let agent = &map.agents[far["id"].as_str().unwrap()];
        let shown = Elsewhere::of(agent).unwrap().to_string();
        assert_eq!(shown, "d-1 waits in the Ruvi of `far`: answer it there");
        assert_eq!(Elsewhere::of(&running.agents[0]), None);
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
    assert_eq!(map.summary[0]["text"], "own");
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
    let said = said(Some(own), &running.agents, &HashMap::new(), Vec::new());
    let ids: Vec<_> = said.agents.iter().map(|a| &*a.id).collect();
    assert_eq!(ids, ["c-1"], "no other project's, whatever its daemon says");
    assert_eq!(said.agents[0].now.as_deref(), Some("Read src/a.rs"));
    assert_eq!(said.pending, []);

    let needs = HashMap::from([((own.to_owned(), "c-1".to_owned()), "review 4".to_owned())]);
    let said = super::said(Some(own), &running.agents, &needs, Vec::new());
    assert_eq!(said.agents[0].state, State::Waiting);
    assert_eq!(said.pending[0].kind, Kind::Review);
    assert_eq!(said.pending[0].agent.as_deref(), Some("c-1"));

    let known = vec![waits(Some("c-1"), "Its work to review")];
    let said = super::said(Some(own), &running.agents, &needs, known.clone());
    assert_eq!(said.pending, known, "once, in the words of its team");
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
    let said = said(Some(Path::new("/p")), &agents, &HashMap::new(), Vec::new());
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(said.agents.len(), MOST_THINGS);
    assert!(
        said.agents
            .iter()
            .all(|agent| agent.state == State::Waiting)
    );
    assert_eq!(said.pending.len(), MOST_THINGS);
}
