//! Which maps there are, where their cards go and what they say.

use std::collections::BTreeMap;

use super::*;
use crate::agents_map_cards::{NEW, WARN};
use crate::roadmap_cards::IMPORT;
use crate::team_places::beyond;

const ROOT: &str = "/p/ruvi";

pub fn task(id: &str, state: &str, area: Option<&str>, more: Value) -> Value {
    let mut task = json!({ "id": id, "goal": format!("Do {id}"), "state": state,
        "owns": [format!("crates/ruvi/src/{id}.rs")], "area": area });
    if let Value::Object(more) = more {
        task.as_object_mut().unwrap().extend(more);
    }
    task
}

pub fn goal(id: &str, state: &str, areas: &[(&str, u32)], tasks: Vec<Value>) -> Value {
    let tasks: Vec<Value> = tasks
        .into_iter()
        .enumerate()
        .map(|(at, mut task)| {
            task["place"] = json!(at + 1);
            task
        })
        .collect();
    let done = tasks.iter().filter(|t| t["state"] == "done").count();
    let areas: Vec<_> = areas
        .iter()
        .map(|(id, place)| json!({ "id": id, "place": place }))
        .collect();
    let place = (areas.len() != 1).then_some(3);
    json!({ "id": id, "name": id, "repoRoot": ROOT, "state": state, "paused": null,
        "done": done, "total": tasks.len(), "running": 0, "tokens": 0, "maxTokens": null,
        "areas": areas, "place": place, "tasks": tasks })
}

/// Two teams, a goal of one, one that both do, and a small one.
fn teams() -> Teams {
    let area = |id: &str, name: &str, place: u32| json!({ "repoRoot": ROOT, "id": id, "name": name, "paths": ["src"], "place": place });
    let agent = |id: &str| json!({ "agent": id });
    let goals = json!([
        goal(
            "langs",
            "running",
            &[("lsp", 1)],
            vec![
                task("go", "done", Some("lsp"), agent("c-1")),
                task("lua", "needs_review", Some("lsp"), agent("c-2")),
                task(
                    "ruby",
                    "waiting",
                    Some("lsp"),
                    json!({ "after": ["go", "lua"] })
                ),
            ]
        ),
        goal(
            "fast",
            "running",
            &[("ui", 1), ("lsp", 2)],
            vec![
                task("draw", "working", Some("ui"), agent("c-3")),
                task(
                    "ask",
                    "stuck",
                    Some("lsp"),
                    json!({ "closed": [
                { "agent": "c-4", "why": "limit" }, { "agent": "c-5", "why": "ended" }] })
                ),
            ]
        ),
        goal(
            "small",
            "running",
            &[("ui", 2)],
            vec![task("one", "working", Some("ui"), agent("c-6")),]
        ),
    ]);
    let areas = json!([
        area("ui", "Interface", 1),
        area("lsp", "Servers", 2),
        area("idle", "Help", 4)
    ]);
    serde_json::from_value(json!({ "areas": areas, "goals": goals })).unwrap()
}

pub fn agents(ids: &[&str]) -> Vec<OnMap> {
    let agent = |id: &&str| {
        json!({ "id": id, "repoRoot": ROOT, "worktree": format!("/wt/{id}"),
            "state": "working", "task": "t", "now": "Bash: cargo test" })
    };
    ids.iter()
        .map(|id| serde_json::from_value(agent(id)).unwrap())
        .collect()
}

pub fn draw(teams: &Teams, agents: &[OnMap], places: &mut Places) -> Cards {
    let scene = Scene {
        agents,
        teams,
        plan: &Plan::default(),
        elsewhere: &BTreeSet::new(),
        needs: &HashMap::from([(((ROOT.into()), "c-2".to_owned()), "review 1".to_owned())]),
        own: Some(Path::new(ROOT)),
        keys: &KeysConfig::default(),
        new: &json!({ "id": NEW }),
    };
    cards(&scene, places)
}

/// The cards of one map: label and title, with the place and the lines.
pub fn on<'a>(
    map: &'a Cards,
    name: Option<&str>,
) -> BTreeMap<String, (Slot, Vec<String>, &'a Value)> {
    let nodes = map.nodes.iter().filter(|n| n["card"]["map"] == json!(name));
    let number = |n: &Value| i16::try_from(n.as_i64().unwrap()).unwrap();
    nodes
        .map(|node| {
            let card = &node["card"];
            let words = |line: &Value| -> String {
                let spans = line.as_array().unwrap().iter();
                spans.map(|s| s["text"].as_str().unwrap()).collect()
            };
            let lines = card["lines"].as_array().unwrap().iter().map(words);
            let place = (
                number(&card["place"]["column"]),
                number(&card["place"]["row"]),
            );
            let name = format!(
                "{} {}",
                card["label"].as_str().unwrap(),
                node["title"].as_str().unwrap()
            );
            (name, (place, lines.collect(), node))
        })
        .collect()
}

/// The map that the card `name` of `cards` opens.
pub fn opens<'a>(cards: &BTreeMap<String, (Slot, Vec<String>, &'a Value)>, name: &str) -> &'a str {
    cards[name].2["card"]["opens"].as_str().unwrap()
}

#[test]
fn the_project_shows_its_teams_and_what_they_share() {
    let map = draw(
        &teams(),
        &agents(&["c-3", "c-6", "chat"]),
        &mut Places::default(),
    );
    let outer = on(&map, None);
    let names: Vec<_> = outer.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            " t",
            "GOAL fast",
            "PROJECT ruvi",
            "TEAM Interface",
            "TEAM Servers"
        ]
    );
    // Born on two sides next to each other, since they share a goal.
    assert_eq!(outer["TEAM Interface"].0, (0, -1));
    assert_eq!(outer["TEAM Servers"].0, (-1, 0));
    // The diagonal between them.
    assert_eq!(outer["GOAL fast"].0, (-1, -1));
    let ends: Vec<_> = map
        .edges
        .iter()
        .map(|edge| (&edge["from"], &edge["to"]))
        .collect();
    let fast = &outer["GOAL fast"].2["id"];
    let hub = &outer["PROJECT ruvi"].2["id"];
    assert!(!ends.contains(&(hub, fast)), "it hangs from its teams only");
    let lines = ends.iter().filter(|(from, _)| *from == fast).count();
    assert_eq!(lines, 2);
    for edge in map.edges.iter().filter(|edge| edge["from"] == *hub) {
        assert_eq!(edge["style"], MUTED, "{edge}");
    }
    assert_eq!(
        outer["PROJECT ruvi"].1,
        ["3 goals · 3 agents", "1 of 6 tasks done", "2 need you"]
    );
    assert_eq!(outer["TEAM Servers"].1, ["2 goals", "2 need you", ""]);
    let ui = &outer["TEAM Interface"];
    assert_eq!(ui.1, ["2 goals", "1 needs you", ""]);
    assert_eq!(ui.2["card"]["status"]["text"], "2 agents");
    assert_eq!(ui.2["card"]["border"], "folder");
    assert_eq!(outer["GOAL fast"].1[3], "Interface + Servers");
    assert_eq!(
        outer["GOAL fast"].1[..2],
        [" 0 of 2 · 2 teams", "1 needs you"]
    );
    let hub: Vec<_> = outer["PROJECT ruvi"].2["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|action| (action["id"].as_str().unwrap(), action["key"].as_str()))
        .collect();
    let after = [(ALL_TEAMS, Some("t")), (IMPORT, Some("c"))];
    assert_eq!(hub, [(NEW, None), after[0], after[1]], "`<CR>` stays");
}

/// A team with no goal leaves the map, and comes back to where it was.
#[test]
fn an_idle_team_is_off_the_map_and_keeps_its_place() {
    let (mut places, mut teams) = (Places::default(), teams());
    let busy = draw(&teams, &agents(&["chat"]), &mut places);
    let cards = on(&busy, None);
    let teams_at = |name: &&String| name.starts_with("TEAM");
    let held: Vec<_> = cards
        .keys()
        .filter(teams_at)
        .map(|name| cards[name].0)
        .collect();
    let was = cards["TEAM Servers"].0;
    // The daemon keeps the places of the teams.
    for area in &mut teams.areas {
        if let Some(&number) = busy.born.iter().find_map(|born| born.teams.get(&area.id)) {
            (area.place, area.chosen) = (number, true);
        }
    }
    let goals = std::mem::take(&mut teams.goals);
    let agents = agents(&["chat", "more", "yet"]);
    let idle = draw(&teams, &agents, &mut places);
    let outer = on(&idle, None);
    assert!(!outer.keys().any(|name| name.starts_with("TEAM")));
    for (place, ..) in outer.values() {
        assert!(!held.contains(place), "{place:?}");
    }
    teams.goals = goals;
    let again = draw(&teams, &agents, &mut places);
    assert_eq!(on(&again, None)["TEAM Servers"].0, was);
}

/// Its card is narrow there: nothing shares the row of its name.
#[test]
fn a_goal_map_leaves_the_names_of_its_teams_whole() {
    let map = draw(&teams(), &agents(&["c-3", "c-6"]), &mut Places::default());
    let fast = on(&map, Some(opens(&on(&map, None), "GOAL fast")));
    let ui = &fast["TEAM Interface"];
    assert_eq!(ui.1, ["", "2 goals", "2 agents", "1 needs you"]);
    assert_eq!(ui.2["card"]["status"], Value::Null);
}

#[test]
fn another_project_has_no_list_of_teams() {
    let mut other = agents(&["far"]);
    other[0].repo_root = "/p/other".into();
    let map = draw(&teams(), &other, &mut Places::default());
    let outer = on(&map, None);
    let beside = &outer["PROJECT other"];
    let actions = beside.2["actions"].as_array().unwrap();
    assert!(actions.iter().all(|action| action["id"] != ALL_TEAMS));
}

#[test]
fn a_team_shows_its_goals_and_the_other_team_beyond_the_shared_one() {
    let map = draw(&teams(), &agents(&["c-3", "c-6"]), &mut Places::default());
    let team = on(&map, Some(opens(&on(&map, None), "TEAM Interface")));
    assert_eq!(team["TEAM Interface"].0, MIDDLE);
    assert_eq!(team["GOAL fast"].0, slot(1));
    assert_eq!(
        team["GOAL fast"].1[1..],
        ["1 needs you", "● c-3 "],
        "not the other team's"
    );
    assert_eq!(team["TEAM Servers"].0, beyond(slot(1)));
    assert_eq!(team["TEAM Servers"].1, ["", "2 goals", "2 need you"]);
    assert_eq!(team["TEAM Servers"].2["card"]["status"], Value::Null);
    // One task: the goal's card has its agent, and `<CR>` opens the chat.
    let small = &team["GOAL small"];
    assert_eq!(small.1, ["Agent: c-6", "Now: Bash: cargo test"]);
    assert_eq!(small.2["card"]["opens"], Value::Null);
    assert_eq!(small.2["actions"][0]["id"], "open");
    let about = &map.teams[small.2["id"].as_str().unwrap()];
    assert_eq!(about.task.as_ref().unwrap().agent.as_deref(), Some("c-6"));
}

#[test]
fn a_goal_shows_who_does_each_task_and_what_needs_you() {
    let map = draw(&teams(), &agents(&["c-3", "c-6"]), &mut Places::default());
    let team = on(&map, Some(opens(&on(&map, None), "TEAM Servers")));
    let langs = on(&map, Some(opens(&team, "GOAL langs")));
    // The goal is above its team, so inside it the team is below.
    assert_eq!(
        (team["GOAL langs"].0, langs["TEAM Servers"].0),
        ((0, -1), (0, 1))
    );
    assert_eq!(langs["AGENT c-1"].1, ["Task: go", "You accepted it"]);
    assert_eq!(langs["AGENT c-2"].1, ["Task: lua", "Needs you: review 1"]);
    assert_eq!(langs["AGENT none yet"].1, ["Task: ruby", "After: lua"]);
    let fast = on(&map, Some(opens(&team, "GOAL fast")));
    assert_eq!(
        (fast["TEAM Interface"].0, fast["TEAM Servers"].0),
        ((-2, 0), (2, 0))
    );
    assert_eq!(
        (fast["AGENT c-3"].0, fast["AGENT c-5"].0),
        ((-1, 0), (1, 0))
    );
    assert_eq!(
        fast["AGENT c-5"].1,
        ["Task: ask", "2 agents gave up", "Needs you: decide"]
    );
}

/// You learn where each card is, so nothing moves while it exists, not even
/// when its goal starts.
#[test]
fn no_card_moves_or_changes_its_id_when_others_go() {
    let (mut places, mut teams) = (Places::default(), teams());
    let place_of = |map: &Cards| -> BTreeMap<String, Value> {
        let nodes = map.nodes.iter();
        nodes
            .map(|n| {
                (
                    n["id"].as_str().unwrap().to_owned(),
                    n["card"]["place"].clone(),
                )
            })
            .collect()
    };
    let before = place_of(&draw(&teams, &agents(&["x", "y", "z"]), &mut places));
    teams.goals.remove(0);
    teams.areas.remove(2);
    let after = place_of(&draw(&teams, &agents(&["y", "z", "new"]), &mut places));
    for (id, place) in after.iter().filter(|(id, _)| before.contains_key(*id)) {
        assert_eq!(&before[id], place, "{id}");
    }
    assert!(after.len() > 8, "{}", after.len());
}

/// Ruvi refuses a map with one id twice, or a line to no card.
#[test]
fn ids_are_unique_and_every_line_has_two_cards() {
    let mut all = teams();
    let plan = all.goals[0].clone();
    all.goals.extend((0..100).map(|n| Goal {
        id: format!("more-{n}"),
        ..plan.clone()
    }));
    let map = draw(&all, &agents(&["c-3", "a", "b"]), &mut Places::default());
    assert_eq!(map.nodes.len(), MAX_CARDS);
    let ids: BTreeSet<_> = map
        .nodes
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), map.nodes.len());
    let known = |end: &Value| ids.contains(end.as_str().unwrap());
    assert!(
        map.edges
            .iter()
            .all(|e| known(&e["from"]) && known(&e["to"]))
    );
    for node in &map.nodes {
        assert!(node["actions"].as_array().unwrap().len() <= 16);
        assert!(node["card"]["lines"].as_array().unwrap().len() <= 4);
    }
}

#[test]
fn another_project_has_a_map_of_its_own() {
    let mut other = agents(&["far"]);
    other[0].repo_root = "/p/other".into();
    let map = draw(&teams(), &other, &mut Places::default());
    let outer = on(&map, None);
    let there = on(&map, Some(opens(&outer, "PROJECT other")));
    assert_eq!(there["PROJECT other"].0, MIDDLE);
    assert!(there.contains_key(" t"));
}

/// Nobody works then, though the task keeps its agent.
#[test]
fn after_the_harness_starts_again_the_map_says_what_waits_for_you() {
    let tasks = vec![
        task("go", "working", None, json!({ "agent": "c-1" })),
        task("lua", "needs_review", None, json!({ "agent": "c-2" })),
        task("ruby", "working", None, json!({ "agent": "c-3" })),
        task("zig", "joining", None, json!({ "agent": "c-4" })),
    ];
    let mut goal = goal("langs", "paused", &[], tasks);
    goal["paused"] = json!("the harness started again");
    let teams = serde_json::from_value(json!({ "goals": [goal], "areas": [] })).unwrap();
    let map = draw(&teams, &agents(&["c-3"]), &mut Places::default());
    let project = on(&map, None);
    assert_eq!(project["GOAL langs"].1[1], "paused · 1 needs you");
    let langs = on(&map, Some(opens(&project, "GOAL langs")));
    assert_eq!(langs["AGENT c-1"].1, ["Task: go", "Goes on with the goal"]);
    let zig = &langs["AGENT c-4"];
    assert_eq!(zig.1, ["Task: zig", "Tested with the others next"]);
    assert_ne!(langs["AGENT c-3"].1[1], "Goes on with the goal");
}

/// Works of two goals that pass alone: both cards say it, and the goal's too.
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
    let map = draw(&teams, &agents(&[]), &mut Places::default());
    let project = on(&map, None);
    let small = &project["GOAL small"];
    assert_eq!(
        small.1,
        [
            "Agent: c-small",
            "Needs you: review its work",
            "Fails with: langs",
            "900 tokens"
        ]
    );
    assert_eq!(small.2["card"]["lines"][2][1]["style"], WARN);
    assert_eq!(project["GOAL langs"].1[2], "Fails with: small +1");
    let langs = on(&map, Some(opens(&project, "GOAL langs")));
    assert_eq!(langs["AGENT c-go"].1[2], "Fails with: small +1");
    assert_eq!(langs["AGENT c-lua"].1[2], "Same code as: fast");
    assert_eq!(langs["AGENT c-zig"].1[2], "900 tokens");
}

/// Ruvi refuses the whole map for one card with more than four lines.
#[test]
fn a_goal_of_two_teams_that_fails_with_another_has_no_more_than_four_lines() {
    let mut teams = teams();
    let clash = json!({ "goal": "langs", "name": "langs", "why": "fails" });
    let draw_task = &mut teams.goals[1].tasks[0];
    draw_task.clashes = vec![serde_json::from_value(clash).unwrap()];
    let map = draw(&teams, &agents(&["c-3"]), &mut Places::default());
    let fast = &on(&map, None)["GOAL fast"].1;
    assert_eq!(
        fast[1..],
        ["1 needs you", "Fails with: langs", "Interface + Servers"]
    );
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
    let map = draw(&teams, &agents(&[]), &mut Places::default());
    let new = opens(&on(&map, None), "GOAL new").to_owned();
    let nodes = map.nodes.iter().filter(|n| n["card"]["map"] == json!(new));
    let said: Vec<String> = nodes
        .filter(|node| node["card"]["label"] == "AGENT")
        .map(|node| {
            let spans = node["card"]["lines"][1].as_array().unwrap().iter();
            spans.map(|s| s["text"].as_str().unwrap()).collect()
        })
        .collect();
    assert_eq!(
        said[..3],
        ["Waits for: small", "Waits for: small +2", "Next in line"]
    );
    assert!(said[3].starts_with("Waits for: A very long name"));
}
