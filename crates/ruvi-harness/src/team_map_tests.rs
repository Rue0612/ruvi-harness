//! Which folders there are, what stands in them and what it says.

use super::*;
use crate::agents_map_cards::NEW;
use crate::roadmap_cards::IMPORT;
use crate::team_list::TaskState;
use crate::team_map_cards::{OPEN_FOLDER, STEPS, TALK};
use crate::team_map_drafts::PLAN;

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

pub fn draw(teams: &Teams, agents: &[OnMap]) -> Cards {
    draw_beside(teams, agents, &BTreeSet::new())
}

fn draw_beside(teams: &Teams, agents: &[OnMap], elsewhere: &BTreeSet<PathBuf>) -> Cards {
    let scene = Scene {
        agents,
        teams,
        plan: &Plan::default(),
        elsewhere,
        needs: &HashMap::from([(((ROOT.into()), "c-2".to_owned()), "review 1".to_owned())]),
        own: Some(Path::new(ROOT)),
        keys: &KeysConfig::default(),
        new: &json!({ "id": NEW }),
    };
    cards(&scene)
}

/// The label and the title of a card.
fn name(node: &Value) -> String {
    let label = node["card"]["label"].as_str().unwrap();
    format!("{label} {}", node["title"].as_str().unwrap())
}

/// The cards on one map in their order, those under a line further in.
fn on<'a>(map: &Cards, name_of: impl Into<Option<&'a str>>) -> Vec<String> {
    let name_of = name_of.into();
    let nodes = map.nodes.iter();
    let here = nodes.filter(|n| n["card"]["map"] == json!(name_of));
    here.map(|node| {
        let indent = if node["card"]["under"].is_null() {
            ""
        } else {
            "  "
        };
        format!("{indent}{}", name(node))
    })
    .collect()
}

/// The card called `named` on the map `on`.
fn card<'a, 'b>(map: &'a Cards, on: impl Into<Option<&'b str>>, named: &str) -> &'a Value {
    let on = on.into();
    let mut here = map.nodes.iter().filter(|n| n["card"]["map"] == json!(on));
    here.find(|node| name(node) == named)
        .unwrap_or_else(|| panic!("no card `{named}`"))
}

pub fn lines(node: &Value) -> Vec<String> {
    let words = |line: &Value| -> String {
        let spans = line.as_array().unwrap().iter();
        spans.map(|s| s["text"].as_str().unwrap()).collect()
    };
    let lines = node["card"]["lines"].as_array().unwrap().iter();
    lines.map(words).collect()
}

/// The map that the card `named` of the outer map opens.
fn opens<'a>(map: &'a Cards, named: &str) -> &'a str {
    card(map, None, named)["card"]["opens"].as_str().unwrap()
}

#[test]
fn the_project_is_an_open_folder_with_its_teams() {
    let map = draw(&teams(), &agents(&["c-3", "c-6", "chat"]));
    let all = ["PROJECT ruvi", "TEAM Interface", "TEAM Servers", " t"];
    assert_eq!(on(&map, None), all, "and not the idle one");
    let project = &map.nodes[0];
    assert_eq!(project["card"]["border"], OPEN_FOLDER);
    let actions = project["actions"].as_array().unwrap().iter();
    let actions: Vec<_> = actions
        .map(|action| (action["id"].as_str().unwrap(), action["key"].as_str()))
        .collect();
    let all = [(NEW, None), (ALL_TEAMS, Some("t")), (IMPORT, Some("c"))];
    assert_eq!(actions, all);
    let servers = card(&map, None, "TEAM Servers");
    assert_eq!(lines(servers), ["2 goals", "2 need you", ""]);
    let ui = card(&map, None, "TEAM Interface");
    assert_eq!(lines(ui), ["2 goals", "1 needs you", ""]);
    assert_eq!(ui["card"]["status"]["text"], "2 agents");
    assert!(map.edges.is_empty(), "no line inside a folder");
}

#[test]
fn a_team_has_a_line_for_each_goal_with_its_agents_under_it() {
    let map = draw(&teams(), &agents(&["c-3", "c-6"]));
    let ui = opens(&map, "TEAM Interface");
    let all = [
        "TEAM Interface",
        "GOAL fast",
        "  AGENT c-3",
        "GOAL small",
        "  AGENT c-6",
    ];
    assert_eq!(on(&map, ui), all, "the agents of its own tasks only");
    let servers = opens(&map, "TEAM Servers");
    let all = [
        "TEAM Servers",
        "GOAL langs",
        "  AGENT c-2",
        "GOAL fast",
        "  AGENT c-5",
    ];
    assert_eq!(on(&map, servers), all, "not what is done or waits");
    let folder = card(&map, ui, "TEAM Interface");
    assert_eq!(folder["card"]["border"], OPEN_FOLDER);
    assert_eq!(folder["id"], json!(ui));
    let fast = card(&map, ui, "GOAL fast");
    assert_eq!(fast["card"]["border"], "heading");
    assert_eq!(card(&map, ui, "AGENT c-3")["card"]["under"], fast["id"]);
    // From the board, `<CR>` shows the goal among its agents.
    assert_eq!(fast["card"]["opens"], json!(ui));
}

#[test]
fn a_goals_line_says_how_far_it_is_and_who_else_does_it() {
    let map = draw(&teams(), &agents(&["c-3", "c-6"]));
    let servers = opens(&map, "TEAM Servers");
    let langs = card(&map, servers, "GOAL langs");
    assert_eq!(lines(langs)[0], " 1 of 3  1 next");
    let bar = &langs["card"]["lines"][0][0]["progress"];
    assert_eq!(*bar, json!({ "done": 1, "total": 3 }));
    let fast = card(&map, servers, "GOAL fast");
    assert_eq!(lines(fast)[0], " 0 of 2 · also in Interface");
    assert_eq!(fast["card"]["waits"], false, "the card of its task does");
    assert_eq!(fast["card"]["status"], Value::Null);
    let stuck = card(&map, servers, "AGENT c-5");
    let said = ["Task: ask", "2 agents gave up", "Needs you: decide"];
    assert_eq!(lines(stuck), said);
    assert_eq!(stuck["card"]["waits"], true);
    let review = card(&map, servers, "AGENT c-2");
    assert_eq!(lines(review), ["Task: lua", "Needs you: review 1"]);
}

/// The goals that nobody works on now still show, with what they wait for.
#[test]
fn a_goals_menu_shows_all_of_its_tasks() {
    let map = draw(&teams(), &agents(&["c-3"]));
    let langs = card(&map, opens(&map, "TEAM Servers"), "GOAL langs");
    let mut actions = langs["actions"].as_array().unwrap().iter();
    assert!(actions.any(|action| action["id"] == STEPS));
    let said = &map.steps[langs["id"].as_str().unwrap()];
    let all = [
        "langs",
        "done: go. You accepted it",
        "waiting: lua. Needs you: review 1",
        "waiting: ruby. After: lua",
    ];
    assert_eq!(said.lines().collect::<Vec<_>>(), all);
}

/// `<CR>` on a goal opens the chat about it, but reads a plan that waits, and
/// the chat of another project is in its own Ruvi.
#[test]
fn a_goals_first_action_is_the_chat_about_it() {
    let first = |map: &Cards| {
        let langs = map.nodes.iter().find(|node| name(node) == "GOAL langs");
        langs.unwrap()["actions"][0]["id"].clone()
    };
    let mut teams = teams();
    assert_eq!(first(&draw(&teams, &[])), TALK);
    teams.goals[0].state = GoalState::Draft;
    assert_eq!(first(&draw(&teams, &[])), PLAN);
}

#[test]
fn agents_of_no_goal_have_a_line_of_their_own_only_beside_goals() {
    let mut teams = teams();
    teams.areas.clear();
    let map = draw(&teams, &agents(&["c-6", "chat"]));
    let shown = on(&map, None);
    let end = &shown[shown.len() - 2..];
    assert_eq!(end, [" No goal", "   t"]);
    let line = card(&map, None, " No goal");
    assert_eq!(line["actions"], json!([]), "there is nothing to do on it");

    teams.goals.clear();
    let map = draw(&teams, &agents(&["chat"]));
    assert_eq!(on(&map, None), ["PROJECT ruvi", " t"]);
}

/// A goal of a team that was removed too.
#[test]
fn goals_of_no_team_are_in_the_project() {
    let mut teams = teams();
    teams.areas.retain(|area| area.id == "ui");
    let map = draw(&teams, &agents(&["c-2", "c-3"]));
    let all = [
        "PROJECT ruvi",
        "TEAM Interface",
        "GOAL langs",
        "  AGENT c-2",
    ];
    assert_eq!(on(&map, None), all);
    let ui = opens(&map, "TEAM Interface");
    let fast = lines(card(&map, ui, "GOAL fast"));
    assert_eq!(fast[0], " 0 of 2");
    assert!(on(&map, ui).contains(&"  AGENT c-5".to_owned()), "it shows");
}

/// The tab starts there.
#[test]
fn it_opens_on_what_needs_you() {
    let first = |teams: &Teams, ids: &[&str]| {
        let map = draw(teams, &agents(ids));
        let node = map
            .nodes
            .iter()
            .find(|n| n["id"].as_str() == map.first.as_deref());
        name(node.unwrap())
    };
    assert_eq!(first(&teams(), &["c-3", "chat"]), "TEAM Interface");
    let mut calm = teams();
    calm.goals.remove(1);
    assert_eq!(first(&calm, &["c-6"]), "TEAM Servers");
    calm.goals.remove(0);
    assert_eq!(
        first(&calm, &["c-6"]),
        "TEAM Interface",
        "else on the first card"
    );
    assert_eq!(first(&Teams::default(), &[]), "PROJECT ruvi");
}

#[test]
fn projects_of_other_ruvis_are_closed_folders_beside_it() {
    let far = PathBuf::from("/p/other");
    let mut agents = agents(&["c-3", "far"]);
    agents[1].repo_root.clone_from(&far);
    let map = draw_beside(&teams(), &agents, &BTreeSet::from([far.clone()]));
    assert_eq!(on(&map, None), ["PROJECT ruvi", "PROJECT other"]);
    let edge = &map.edges[0];
    let ends = [&map.nodes[0]["id"], &map.nodes[1]["id"]];
    assert_eq!([&edge["from"], &edge["to"]], ends);
    let own = opens(&map, "PROJECT ruvi");
    assert_eq!(on(&map, own)[..2], ["PROJECT ruvi", "TEAM Interface"]);
    let there = opens(&map, "PROJECT other");
    assert_eq!(on(&map, there), ["PROJECT other", " t"]);
    let folder = card(&map, there, "PROJECT other");
    assert_eq!(folder["actions"], json!([]), "only its own Ruvi changes it");
    assert_eq!(json!(map.elsewhere[&far]), map.nodes[1]["id"]);
    // It starts in this Ruvi's project.
    let first = card(&map, own, "TEAM Interface");
    assert_eq!(json!(map.first), first["id"]);
}

/// You learn where a card is, so another that comes or goes changes neither
/// its id nor its order.
#[test]
fn no_card_changes_its_id_when_others_go() {
    let mut teams = teams();
    let ids = |map: &Cards| -> Vec<String> {
        let nodes = map.nodes.iter();
        nodes
            .map(|n| n["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let before = ids(&draw(&teams, &agents(&["x", "y", "z"])));
    teams.goals.remove(0);
    let after = ids(&draw(&teams, &agents(&["y", "z"])));
    let left: Vec<_> = before.iter().filter(|id| after.contains(id)).collect();
    assert_eq!(left, after.iter().collect::<Vec<_>>());
    assert!(after.len() > 8, "{}", after.len());
}

/// Ruvi refuses a map with one id twice, or with a card under no line.
#[test]
fn many_goals_stay_within_what_ruvi_takes() {
    let mut all = teams();
    let plan = all.goals[0].clone();
    all.goals.extend((0..300).map(|n| Goal {
        id: format!("more-{n}"),
        ..plan.clone()
    }));
    let map = draw(&all, &agents(&["c-3", "a", "b"]));
    assert_eq!(map.nodes.len(), MAX_CARDS);
    let ids: BTreeSet<_> = map
        .nodes
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), map.nodes.len());
    for node in &map.nodes {
        let under = node["card"]["under"].as_str();
        assert!(under.is_none_or(|line| ids.contains(line)), "{node}");
        assert!(node["actions"].as_array().unwrap().len() <= 16);
        assert!(node["card"]["lines"].as_array().unwrap().len() <= 4);
    }
    let last = map.summary.last().unwrap()["text"].as_str().unwrap();
    assert!(last.ends_with(" not shown"), "{last}");
}

/// Ruvi refuses a map with a card that is there twice.
#[test]
fn two_agents_in_one_worktree_share_a_card() {
    let mut both = agents(&["c-7", "c-8"]);
    both[1].worktree = both[0].worktree.clone();
    let map = draw(&Teams::default(), &both);
    let id = both[0].card_id();
    let shown = map.nodes.iter().filter(|n| n["id"] == *id);
    assert_eq!(shown.count(), 1);
    assert_eq!(map.agents[&id].id, "c-7", "its menu is about that one");
    assert_eq!(map.summary.last().unwrap()["text"], "1 not shown");
}

/// Ruvi counts the cards that wait, on all the maps together.
#[test]
fn a_draft_of_two_teams_waits_on_one_of_its_lines() {
    let mut teams = teams();
    teams.goals.truncate(2);
    teams.goals[1].state = GoalState::Draft;
    for task in &mut teams.goals[1].tasks {
        task.state = TaskState::Draft;
    }
    let map = draw(&teams, &agents(&[]));
    let lines: Vec<_> = map.nodes.iter().filter(|n| n["title"] == "fast").collect();
    let waits: Vec<_> = lines.iter().map(|n| &n["card"]["waits"]).collect();
    assert_eq!(waits, [true, false]);
    assert_eq!(lines[1]["card"]["status"]["text"], "▲ plan needs you");
    let servers = on(&map, opens(&map, "TEAM Servers"));
    assert_eq!(servers.last().unwrap(), "GOAL fast", "drafts come last");
    let map = draw(&self::teams(), &agents(&["c-3"]));
    let waiting = map.nodes.iter().filter(|n| n["card"]["waits"] == true);
    assert_eq!(waiting.count(), 2, "a review and a stuck task");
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
    let map = draw(&teams, &agents(&["c-3"]));
    let says = |named: &str| lines(card(&map, None, named));
    let status = &card(&map, None, "GOAL langs")["card"]["status"]["text"];
    assert_eq!(status, "paused · 1 needs you");
    assert_eq!(says("AGENT c-1"), ["Task: go", "Goes on with the goal"]);
    assert_eq!(
        says("AGENT c-4"),
        ["Task: zig", "Tested with the others next"]
    );
    assert_ne!(says("AGENT c-3")[1], "Goes on with the goal");
}

#[path = "team_map_tasks_tests.rs"]
mod tasks;
