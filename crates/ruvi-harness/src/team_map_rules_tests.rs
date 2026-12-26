//! Rules of the project's map over many teams and a history of goals.

use std::collections::BTreeMap;

use super::*;
use crate::team_list::Teams;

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
