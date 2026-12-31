//! Rules of the project's map over many teams and a history of goals.

use std::collections::BTreeMap;

use super::*;
use crate::team_list::Teams;
use crate::team_places::{between, near_teams, number_of};

/// Teams `0..count` in the places the daemon gives, and `goals` of them.
fn teams_of(count: usize, goals: &[(usize, Vec<usize>)]) -> Teams {
    let areas: Vec<_> = (0..count)
        .map(|n| {
            json!({ "repoRoot": "/p/ruvi", "id": format!("t{n}"), "name": format!("T{n}"),
            "paths": ["src"], "place": n + 1 })
        })
        .collect();
    let goals: Vec<_> = goals
        .iter()
        .map(|(id, of)| {
            let areas: Vec<_> = of
                .iter()
                .map(|team| json!({ "id": format!("t{team}"), "place": id + 1 }))
                .collect();
            json!({ "id": format!("g{id}"), "name": format!("G{id}"), "repoRoot": "/p/ruvi",
                "state": "running", "done": 0, "areas": areas, "place": count + id + 1,
                "tasks": [] })
        })
        .collect();
    serde_json::from_value(json!({ "areas": areas, "goals": goals })).unwrap()
}

fn draw(teams: &Teams, places: &mut Places) -> Cards {
    draw_with(&[], teams, places)
}

fn draw_with(agents: &[OnMap], teams: &Teams, places: &mut Places) -> Cards {
    let scene = Scene {
        agents,
        teams,
        plan: &Plan::default(),
        elsewhere: &BTreeSet::new(),
        needs: &HashMap::new(),
        own: Some(Path::new("/p/ruvi")),
        keys: &KeysConfig::default(),
        new: &json!({ "id": "new" }),
    };
    cards(&scene, places)
}

/// The place of every card, by its map and id.
fn places_of(map: &Cards) -> BTreeMap<(String, String), (i64, i64)> {
    let of = |node: &Value| {
        let card = &node["card"];
        let map = card["map"].as_str().unwrap_or_default().to_owned();
        let at = |way: &str| card["place"][way].as_i64().unwrap();
        (
            (map, node["id"].as_str().unwrap().to_owned()),
            (at("column"), at("row")),
        )
    };
    map.nodes.iter().map(of).collect()
}

/// Two teams beyond one goal: the second stands next to the middle, and new
/// goals must not push it away.
#[test]
fn a_new_goal_moves_no_team_on_a_teams_map() {
    let (mut places, mut goals) = (Places::default(), vec![(0, vec![0, 1, 2])]);
    let mut before = BTreeMap::new();
    for step in 1..10 {
        let now = places_of(&draw(&teams_of(4, &goals), &mut places));
        for (card, place) in &now {
            assert_eq!(
                before.get(card).unwrap_or(place),
                place,
                "step {step}: {card:?}"
            );
        }
        before = now;
        goals.push((step, vec![0]));
    }
}

/// Interface, Language server, Editing, Packages, Plugins and Search, in the
/// order their goals started.
fn example() -> Vec<(usize, Vec<usize>)> {
    let goals = [[0, 1], [1, 2], [0, 3], [0, 2], [3, 4], [5, 1]];
    goals.iter().map(|of| of.to_vec()).enumerate().collect()
}

/// The place of each card of the project's map, by its title.
fn titled(map: &Cards) -> BTreeMap<String, (i64, i64)> {
    let nodes = map.nodes.iter().filter(|n| n["card"]["map"].is_null());
    let at = |n: &Value, way: &str| n["card"]["place"][way].as_i64().unwrap();
    nodes
        .map(|n| {
            let title = n["title"].as_str().unwrap().to_owned();
            (title, (at(n, "column"), at(n, "row")))
        })
        .collect()
}

/// The goals start one at a time, and Ruvi draws after each.
#[test]
fn a_team_is_born_near_the_teams_it_shares_goals_with() {
    let mut places = Places::default();
    let mut born = Vec::new();
    let mut map = None;
    for started in 1..=6 {
        let teams = kept(teams_of(11, &example()[..started]), &born);
        let drawn = draw(&teams, &mut places);
        born.extend(drawn.born.clone());
        map = Some(drawn);
    }
    let now = titled(&map.unwrap());
    let teams = [(0, -1), (-1, 0), (0, 1), (1, 0), (1, -2), (-1, -2)];
    let goals = [(-1, -1), (-1, 1), (1, -1), (1, 1), (1, -3), (-1, -3)];
    for (n, place) in teams.iter().enumerate() {
        assert_eq!(now[&format!("T{n}")], *place, "team {n}: {now:?}");
    }
    for (n, place) in goals.iter().enumerate() {
        assert_eq!(now[&format!("G{n}")], *place, "goal {n}: {now:?}");
    }
    let born_teams: usize = born.iter().map(|born| born.teams.len()).sum();
    assert_eq!(born_teams, 6, "each once, and idle teams get no place");
}

/// A team keeps its place while it is idle and after Ruvi starts again, and
/// no new card takes it.
#[test]
fn a_team_keeps_the_place_it_was_born_in() {
    let map = draw(&teams_of(11, &example()), &mut Places::default());
    let again = draw(
        &kept(teams_of(11, &example()), &map.born),
        &mut Places::default(),
    );
    assert_eq!(titled(&again), titled(&map));
    assert!(again.born.is_empty(), "{:?}", again.born);

    // Search and Plugins are idle now, and two other teams start.
    let later = vec![(0, vec![0, 1]), (6, vec![6, 7])];
    let now = titled(&draw(
        &kept(teams_of(11, &later), &map.born),
        &mut Places::default(),
    ));
    let before = titled(&map);
    assert_eq!(now["T0"], before["T0"]);
    for new in ["T6", "T7"] {
        assert!(!before.values().any(|at| *at == now[new]), "{new}: {now:?}");
    }
}

/// Agents of no team have their cards already when the first teams start:
/// none of them takes their places.
#[test]
fn a_new_team_takes_no_place_of_an_agent_without_a_team() {
    let agent = |n: usize| {
        let agent = json!({ "id": format!("claude-{n}"), "repoRoot": "/p/ruvi",
            "worktree": format!("/wt/{n}"), "state": "working", "task": "t", "now": "x" });
        serde_json::from_value::<OnMap>(agent).unwrap()
    };
    // Enough to fill every place next to the middle.
    let agents: Vec<_> = (0..8).map(agent).collect();
    let mut places = Places::default();
    let before = places_of(&draw_with(&agents, &teams_of(4, &[]), &mut places));
    let teams = teams_of(4, &[(0, vec![0, 1])]);
    let now = places_of(&draw_with(&agents, &teams, &mut places));
    for (card, place) in &before {
        assert_eq!(now[card], *place, "{card:?} moved: {before:?} {now:?}");
    }
}

/// Corners stay free for goals, and no line runs along the middle column.
#[test]
fn no_team_is_born_in_a_corner_or_far_up_the_middle() {
    let mut taken = BTreeSet::new();
    for _ in 0..30 {
        let at = near_teams(&[], &taken)[0];
        assert!(!(at.0.abs() == 1 && at.1.abs() == 1), "{at:?}");
        assert!(at.0 != 0 || at.1.abs() == 1, "{at:?}");
        assert!(taken.insert(at), "{at:?}");
    }
}

/// Goals come and go over every pair of teams: no card moves while it exists,
/// and no two of a map share a place.
#[test]
fn no_card_moves_over_a_history_of_goals() {
    for count in [3_usize, 5, 8, 11] {
        let (mut places, mut goals) = (Places::default(), Vec::new());
        let mut before = BTreeMap::new();
        for step in 0..40 {
            let first = step % count;
            let second = (first + 1 + step / count % (count - 1)) % count;
            goals.push((
                step,
                if step % 3 == 0 {
                    vec![first]
                } else {
                    vec![first, second]
                },
            ));
            if goals.len() > 4 {
                goals.remove(step % 3);
            }
            let now = places_of(&draw(&teams_of(count, &goals), &mut places));
            let mut taken = BTreeSet::new();
            for (card, place) in &now {
                let was = before.get(card).unwrap_or(place);
                assert_eq!(was, place, "{count} teams, step {step}: {card:?} moved");
                assert!(
                    taken.insert((&card.0, place)),
                    "step {step}: {card:?} {place:?}"
                );
            }
            before = now;
        }
    }
}

/// The teams and goals of `teams_of`, as after the daemon kept `born`.
fn kept(mut teams: Teams, born: &[Born]) -> Teams {
    for area in &mut teams.areas {
        let number = born.iter().find_map(|born| born.teams.get(&area.id));
        if let Some(&number) = number {
            (area.place, area.chosen) = (number, true);
        }
    }
    for goal in &mut teams.goals {
        let number = born.iter().find_map(|born| born.goals.get(&goal.id));
        if let Some(&number) = number {
            (goal.place, goal.chosen) = (Some(number), true);
        }
    }
    teams
}

/// The places of the project's map only, without the teams.
fn goals_of(map: &Cards) -> BTreeMap<String, (i64, i64)> {
    let all = places_of(map).into_iter();
    all.filter_map(|((map, id), at)| (map.is_empty() && id.starts_with('g')).then_some((id, at)))
        .collect()
}

/// A goal stays where it was put after Ruvi starts again, also when one that
/// was there before it is gone.
#[test]
fn a_goal_keeps_its_place_after_ruvi_starts_again() {
    let mut goals = vec![(0, vec![0, 1]), (1, vec![0, 1]), (2, vec![0, 2])];
    let map = draw(&teams_of(4, &goals), &mut Places::default());
    let [born] = map.born.as_slice() else {
        panic!("one project: {:?}", map.born);
    };
    assert_eq!(born.root, Path::new("/p/ruvi"));
    assert_eq!(born.goals.len(), 3);

    goals.remove(0);
    let again = draw(
        &kept(teams_of(4, &goals), &map.born),
        &mut Places::default(),
    );
    let mut before = goals_of(&map);
    before.retain(|id, _| goals_of(&again).contains_key(id));
    assert_eq!(goals_of(&again), before);
    assert!(again.born.is_empty(), "{:?}", again.born);
}

/// The places above and below the middle have numbers too.
#[test]
fn every_place_a_goal_can_take_has_a_number() {
    for place in between(&[(1, 0), (-1, 0)], &[]) {
        let number = number_of(place).unwrap();
        assert_eq!(slot(number), place);
    }
}

/// Ruvi refuses a map with a card that is there twice.
#[test]
fn two_agents_in_one_worktree_share_a_card() {
    let agent = |id: &str| {
        serde_json::from_value(json!({ "id": id, "repoRoot": "/p/ruvi", "worktree": "/wt",
            "state": "working", "task": "t", "now": null }))
        .unwrap()
    };
    let agents = [agent("c-1"), agent("c-2")];
    let teams = teams_of(1, &[(0, vec![0])]);
    let map = draw_with(&agents, &teams, &mut Places::default());
    let card = agents[0].card_id();
    let shown: Vec<_> = map.nodes.iter().filter(|n| n["id"] == *card).collect();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["card"]["lines"][0][0]["text"], "c-1");
    assert_eq!(map.agents[&card].id, "c-1", "its menu is about that one");
    assert_eq!(map.edges.iter().filter(|e| e["to"] == *card).count(), 1);
    assert_eq!(map.summary.last().unwrap()["text"], "1 not shown");
}

/// Ruvi refuses a map with more lines, also when all its cards fit.
#[test]
fn many_goals_of_many_teams_stay_within_the_lines_ruvi_takes() {
    let goals: Vec<_> = (0..5).map(|n| (n, (0..15).collect())).collect();
    let teams = teams_of(15, &goals);
    let map = draw(&teams, &mut Places::default());
    assert!(map.nodes.len() < MAX_CARDS);
    assert_eq!(map.edges.len(), 1024);
    let last = map.summary.last().unwrap()["text"].as_str().unwrap();
    assert!(last.ends_with(" lines not shown"), "{last}");
}

/// Ruvi counts the cards that wait, on all the maps together.
#[test]
fn a_goal_of_two_teams_that_waits_is_marked_on_one_of_its_cards() {
    let task = |id: &str, state: &str| json!({ "id": id, "goal": id, "state": state, "place": 1, "owns": [], "area": "t0" });
    let goal = |id: &str, tasks: Vec<Value>| {
        json!({ "id": id, "name": id, "repoRoot": "/p/ruvi", "state": "running", "done": 0,
            "areas": [{ "id": "t0", "place": 1 }, { "id": "t1", "place": 1 }],
            "place": 3, "tasks": tasks })
    };
    let mut teams = teams_of(2, &[]);
    let alone = goal("alone", vec![task("one", "needs_review")]);
    let pair = goal("pair", vec![task("two", "stuck"), task("three", "working")]);
    teams.goals = serde_json::from_value(json!([alone, pair])).unwrap();
    let map = draw(&teams, &mut Places::default());
    let waiting = |title: &str| {
        let named = map.nodes.iter().filter(|n| n["title"] == title);
        let waits: Vec<_> = named.map(|n| n["card"]["waits"] == true).collect();
        let marked = waits.iter().filter(|waits| **waits).count();
        (waits.len(), marked)
    };
    assert_eq!(
        waiting("alone"),
        (3, 1),
        "on the project's map and in each team"
    );
    assert_eq!(waiting("pair").1, 0, "its stuck task has a card");
    let all = map.nodes.iter().filter(|n| n["card"]["waits"] == true);
    assert_eq!(all.count(), 2);
}
