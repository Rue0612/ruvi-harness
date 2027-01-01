//! The projects of the other Ruvis, each a folder beside this one's.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::super::MAX_CARDS;
use super::super::tests::{agents, card, draw_beside, lines, on, teams};
use crate::agents_map_cards::{Cards, State};
use crate::other_ruvis_said::{Agent, Goal, GoalIs, Kind, Team, There, Waits};
use crate::team_map_cards::OPEN_FOLDER;

const FAR: &str = "/p/far";

fn team(id: &str, name: &str) -> Team {
    Team {
        id: id.to_owned(),
        name: name.to_owned(),
        with: None,
    }
}

fn goal(id: &str, state: GoalIs, teams: &[&str]) -> Goal {
    Goal {
        id: id.to_owned(),
        name: format!("Do {id}"),
        state,
        done: 1,
        next: 2,
        total: 5,
        teams: teams.iter().map(|&id| id.to_owned()).collect(),
    }
}

fn agent(id: &str, state: State, on: Option<(&str, &str)>) -> Agent {
    Agent {
        id: id.to_owned(),
        state,
        task: Some(format!("Said to {id}")),
        now: Some("Read: src/lib.rs".to_owned()),
        goal: on.map(|(goal, _)| goal.to_owned()),
        team: on.map(|(_, team)| team.to_owned()),
    }
}

fn waits(kind: Kind, text: &str, agent: Option<&str>, goal: Option<&str>) -> Waits {
    Waits {
        kind,
        text: text.to_owned(),
        place: "somewhere".to_owned(),
        agent: agent.map(str::to_owned),
        goal: goal.map(str::to_owned),
    }
}

/// Three teams, one with nothing to do; a goal of two teams, a plan to
/// approve, and an agent of no goal.
fn there() -> There {
    There {
        teams: vec![
            team("box", "Sandbox"),
            team("run", "Agent"),
            team("idle", "Help"),
        ],
        goals: vec![
            goal("limits", GoalIs::Running, &["run", "box"]),
            goal("later", GoalIs::Draft, &["run"]),
        ],
        agents: vec![
            agent("c-1", State::Working, Some(("limits", "run"))),
            agent("c-2", State::Idle, Some(("limits", "box"))),
            agent("c-3", State::Working, None),
        ],
        pending: vec![
            waits(
                Kind::Review,
                "lua: its work to review",
                Some("c-2"),
                Some("limits"),
            ),
            waits(
                Kind::Plan,
                "Do later: 5 tasks to approve",
                None,
                Some("later"),
            ),
        ],
    }
}

fn drawn(there: There) -> Cards {
    let others = [(PathBuf::from(FAR), there)].into();
    draw_beside(&teams(), &agents(&["c-3"]), &others)
}

/// The map of the folder that the card `named` is.
fn inside<'a>(map: &'a Cards, named: &str) -> &'a str {
    let is_it = |node: &&Value| node["title"] == named && node["card"]["border"] == OPEN_FOLDER;
    let node = map.nodes.iter().find(is_it).unwrap();
    node["card"]["map"].as_str().unwrap()
}

#[test]
fn every_open_project_is_a_folder_and_this_one_is_first() {
    let others = ["/z/apart", "/a/zoo", "/p/far"];
    let others = others.map(|path| (PathBuf::from(path), There::default()));
    let map = draw_beside(&teams(), &agents(&["c-3"]), &others.into());
    let title = |id: &String| {
        let node = map.nodes.iter().find(|node| node["id"] == **id).unwrap();
        assert_eq!(node["card"]["border"], OPEN_FOLDER);
        node["title"].as_str().unwrap().to_owned()
    };
    let titles: Vec<_> = map.map_folders.iter().map(title).collect();
    assert_eq!(titles, ["ruvi", "apart", "far", "zoo"], "then by name");
    assert_eq!(map.summary[0]["text"], "4 projects");
    assert_eq!(map.edges, [Value::Null; 0]);
    let alone = draw_beside(&teams(), &agents(&["c-3"]), &[].into());
    assert_eq!(alone.map_folders, [""; 0]);
    assert_eq!(alone.summary[0]["text"], "ruvi");
}

/// So nothing moves under the user when another Ruvi opens or closes.
#[test]
fn this_project_is_the_same_with_and_without_others() {
    let alone = draw_beside(&teams(), &agents(&["c-3"]), &[].into());
    let map = drawn(there());
    assert_eq!(map.nodes[..alone.nodes.len()], alone.nodes);
    assert_eq!(map.first, alone.first);
}

/// A tab has room for a few words: the number that needs you comes first.
#[test]
fn a_folder_says_in_short_what_is_in_it() {
    let map = drawn(there());
    let far = card(&map, inside(&map, "far"), "PROJECT far");
    assert_eq!(lines(far), ["2 teams", "▲ 2 need you"]);
    assert_eq!(far["card"]["lines"][1][0]["text"], "▲ 2");
    assert_eq!(far["actions"], json!([]), "only its own Ruvi changes it");
    assert_eq!(json!(map.elsewhere[Path::new(FAR)]), far["id"]);

    let mut calm = there();
    calm.pending.clear();
    calm.goals.pop();
    let map = drawn(calm);
    let far = card(&map, inside(&map, "far"), "PROJECT far");
    assert_eq!(lines(far), ["2 teams", "● working"]);

    let map = drawn(There::default());
    let far = card(&map, inside(&map, "far"), "PROJECT far");
    assert_eq!(lines(far), ["no agents yet"]);
    let own = card(&map, None, "PROJECT ruvi");
    assert_eq!(lines(own), ["2 teams", "▲ 2 need you"]);
}

#[test]
fn another_project_has_its_busy_teams_and_agents() {
    let map = drawn(there());
    let here = inside(&map, "far");
    let all = ["PROJECT far", "TEAM Sandbox", "TEAM Agent", " Said to c-3"];
    assert_eq!(on(&map, here), all, "and not the idle one");
    let run = card(&map, here, "TEAM Agent");
    assert_eq!(lines(run), ["2 goals", "2 need you", ""]);
    assert_eq!(run["card"]["status"]["text"], "1 agent");
    assert_eq!(run["actions"], json!([]));
    assert_eq!(run["card"]["opens"], inside(&map, "Agent"));
}

#[test]
fn a_team_there_has_its_goals_over_its_agents() {
    let map = drawn(there());
    let run = inside(&map, "Agent");
    let all = [
        "TEAM Agent",
        "GOAL Do limits",
        "  AGENT c-1",
        "GOAL Do later",
    ];
    assert_eq!(on(&map, run), all, "a plan that waits comes last");
    let limits = card(&map, run, "GOAL Do limits");
    assert_eq!(lines(limits), [" 1 of 5  2 next · also in Sandbox"]);
    let bar = &limits["card"]["lines"][0][0]["progress"];
    assert_eq!(*bar, json!({ "done": 1, "total": 5 }));
    assert_eq!(limits["actions"], json!([]));
    let agent = card(&map, run, "AGENT c-1");
    assert_eq!(lines(agent), ["Task: Said to c-1", "Now: Read: src/lib.rs"]);
    let later = card(&map, run, "GOAL Do later");
    assert_eq!(later["card"]["status"]["text"], "▲ plan needs you");
    assert_eq!(later["card"]["waits"], true);
}

/// The daemon of that project calls it idle; its Ruvi says what it needs.
#[test]
fn an_agent_with_something_to_answer_says_what() {
    let map = drawn(there());
    let sandbox = inside(&map, "Sandbox");
    let agent = card(&map, sandbox, "AGENT c-2");
    assert_eq!(
        lines(agent),
        ["Task: Said to c-2", "Needs you: lua: its work to review"]
    );
    assert_eq!(agent["card"]["waits"], true);
    let said = map.there[agent["id"].as_str().unwrap()].to_string();
    assert_eq!(said, "c-2 waits in the Ruvi of `far`: answer it there");
}

/// Else `▲ 1` would be on the folder with nothing in it to go to.
#[test]
fn what_waits_without_an_agent_has_a_card() {
    let mut there = there();
    let stuck = "ask: 2 agents gave up";
    let out = "Claude ran out: 1 goal waits";
    there.pending = vec![
        waits(Kind::Stuck, stuck, None, Some("limits")),
        waits(Kind::Limit, out, None, None),
    ];
    there.goals.pop();
    let map = drawn(there);
    let here = inside(&map, "far");
    let named = |on: &str, text: &str| {
        let mut nodes = map.nodes.iter();
        let is_it = |node: &&Value| node["title"] == text && node["card"]["map"] == on;
        nodes.find(is_it).unwrap()
    };
    let limit = named(here, out);
    assert_eq!(limit["card"]["waits"], true);
    let run = inside(&map, "Agent");
    let stuck = named(run, stuck);
    let goal = card(&map, run, "GOAL Do limits");
    assert_eq!(stuck["card"]["under"], goal["id"]);
    let said = map.there[stuck["id"].as_str().unwrap()].to_string();
    assert_eq!(said, "This waits in the Ruvi of `far`: answer it there");
    let far = card(&map, here, "PROJECT far");
    assert_eq!(lines(far), ["2 teams", "▲ 2 need you"]);
}

#[test]
fn goals_of_no_team_are_in_the_project_there() {
    let there = There {
        goals: vec![goal("alone", GoalIs::Paused, &[])],
        agents: vec![
            agent("c-1", State::Working, Some(("alone", ""))),
            agent("c-3", State::Idle, None),
        ],
        ..There::default()
    };
    let map = drawn(there);
    let here = inside(&map, "far");
    let all = [
        "PROJECT far",
        "GOAL Do alone",
        "  AGENT c-1",
        " No goal",
        "   Said to c-3",
    ];
    assert_eq!(on(&map, here), all);
    let status = &card(&map, here, "GOAL Do alone")["card"]["status"]["text"];
    assert_eq!(status, "paused");
    assert_eq!(lines(card(&map, here, "PROJECT far"))[0], "2 agents");
}

/// Ruvi counts the cards that wait, on all the maps together.
#[test]
fn each_thing_that_waits_there_is_one_card() {
    let mut there = there();
    there.goals[1].teams = vec!["run".to_owned(), "box".to_owned()];
    let again = there.pending[0].clone();
    there.pending.push(Waits {
        text: "go: its work to review".to_owned(),
        ..again
    });
    let map = drawn(there);
    let alone = draw_beside(&teams(), &agents(&["c-3"]), &[].into());
    let waiting = |map: &Cards| {
        let nodes = map.nodes.iter();
        nodes.filter(|node| node["card"]["waits"] == true).count()
    };
    assert_eq!(waiting(&map) - waiting(&alone), 2, "an agent and a plan");
}

/// Ruvi refuses a map with one id twice, or with too many cards. This project
/// and every folder come before what is in the others.
#[test]
fn many_projects_stay_within_what_ruvi_takes() {
    let many = || There {
        agents: (0..60)
            .map(|n| agent(&format!("c-{n}"), State::Working, None))
            .collect(),
        ..there()
    };
    let others = (0..31).map(|n| (PathBuf::from(format!("/p/{n}")), many()));
    let map = draw_beside(&teams(), &agents(&["c-3"]), &others.collect());
    assert_eq!(map.nodes.len(), MAX_CARDS);
    assert_eq!(map.map_folders.len(), 32);
    let ids: BTreeSet<_> = map.nodes.iter().map(|node| node["id"].as_str()).collect();
    assert_eq!(ids.len(), map.nodes.len());
    let has = |id: &String| ids.contains(&Some(id.as_str()));
    assert!(map.map_folders.iter().all(has));
    let last = map.summary.last().unwrap()["text"].as_str().unwrap();
    assert!(last.ends_with(" not shown"), "{last}");
}
