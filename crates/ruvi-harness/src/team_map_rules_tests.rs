//! Rules of the project's map over many teams and a history of goals.

use std::collections::BTreeMap;

use super::*;
use crate::team_birth::Born;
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

/// The teams and goals of `teams_of`, as after the daemon kept `born`.
fn kept(mut teams: Teams, born: &[Born]) -> Teams {
    for born in born {
        for area in &mut teams.areas {
            if let Some(&n) = born.teams.get(&area.id) {
                (area.place, area.chosen) = (n, true);
            }
        }
        for goal in &mut teams.goals {
            if let Some(&n) = born.goals.get(&goal.id) {
                (goal.place, goal.chosen) = (Some(n), true);
            }
        }
    }
    teams
}

/// The places of the project's map only.
fn project(map: &Cards) -> BTreeMap<String, (i64, i64)> {
    let all = places_of(map).into_iter();
    all.filter_map(|((map, id), at)| map.is_empty().then_some((id, at)))
        .collect()
}

#[test]
fn a_new_card_is_born_in_a_place_that_is_sent_to_be_kept() {
    let goals = vec![(0, vec![0, 1]), (1, vec![2, 3])];
    let map = draw(&teams_of(4, &goals), &mut Places::default());

    let [born] = map.born.as_slice() else {
        panic!("one project: {:?}", map.born);
    };
    assert_eq!(born.root, Path::new("/p/ruvi"));
    assert_eq!(born.teams.len(), 4);
    assert_eq!(born.goals.len(), 2);

    // After Ruvi starts again, every card is where it was, and no other
    // place is asked for.
    let again = draw(
        &kept(teams_of(4, &goals), &map.born),
        &mut Places::default(),
    );
    assert_eq!(project(&again), project(&map));
    assert!(again.born.is_empty(), "{:?}", again.born);
}

#[test]
fn a_chosen_place_wins_over_what_this_ruvi_had() {
    let goals = vec![(0, vec![0, 1])];
    let mut places = Places::default();
    let map = draw(&teams_of(2, &goals), &mut places);
    let mut other = map.born.clone();
    // Another Ruvi's choice came first.
    other[0].goals.insert("g0".to_owned(), 8);
    let now = draw(&kept(teams_of(2, &goals), &other), &mut places);
    let goal = card_id("g", &Path::new("").join("g0"));
    assert_eq!(project(&now)[&goal], (-1, 1));
}

#[test]
fn a_team_with_nothing_to_do_holds_no_place_until_it_has_one_chosen() {
    let map = draw(&teams_of(6, &[(0, vec![4, 5])]), &mut Places::default());
    let born = &map.born[0];
    assert_eq!(
        born.teams.keys().collect::<Vec<_>>(),
        ["t4", "t5"],
        "only those with a goal"
    );
    // They take the nearest places, not the corners their numbers stood for.
    let mut near: Vec<_> = born.teams.values().copied().collect();
    near.sort_unstable();
    assert_eq!(near, [1, 2]);
}
