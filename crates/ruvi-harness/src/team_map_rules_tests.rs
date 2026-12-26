//! Rules of the project's map over many teams and a history of goals.

use std::collections::BTreeMap;

use super::*;
use crate::team_list::Teams;
use crate::team_places::{between, number_of, team_slot};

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
    let scene = Scene {
        agents: &[],
        teams,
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

#[test]
fn teams_leave_the_corners_to_goals() {
    let taken: BTreeSet<_> = (1..=40).map(team_slot).collect();
    assert_eq!(taken.len(), 40, "one place each");
    for corner in [(1, -1), (1, 1), (-1, -1), (-1, 1), MIDDLE] {
        assert!(!taken.contains(&corner), "{corner:?}");
    }
}

/// With many teams, a goal of the first two is in the corner between them.
#[test]
fn a_goal_of_two_sides_stays_between_them() {
    for count in [2, 4, 8, 11, 16] {
        let map = draw(&teams_of(count, &[(0, vec![0, 1])]), &mut Places::default());
        let goal = map
            .nodes
            .iter()
            .find(|n| n["card"]["map"].is_null() && n["title"] == "G0");
        let place = &goal.unwrap()["card"]["place"];
        assert_eq!(*place, json!({ "column": 1, "row": -1 }), "{count} teams");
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
