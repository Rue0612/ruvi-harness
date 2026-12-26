use serde_json::{Value, json};

use super::*;

fn map(tidy: bool) -> Cards {
    let node = |map: Value| json!({ "id": "a", "actions": [], "card": { "map": map } });
    Cards {
        nodes: vec![node(Value::Null), node(json!("P1"))],
        tidy: tidy.then(Tidy::default),
        ..Cards::default()
    }
}

/// The ids and keys of the actions of each card.
fn actions(map: &Cards) -> Vec<Vec<(String, String)>> {
    let of = |action: &Value| {
        let text = |name: &str| action[name].as_str().unwrap_or_default().to_owned();
        (text("id"), text("key"))
    };
    let nodes = map.nodes.iter();
    nodes
        .map(|node| node["actions"].as_array().unwrap().iter().map(of).collect())
        .collect()
}

#[test]
fn the_cards_of_the_projects_map_tidy_it_and_put_it_back() {
    let keys = KeysConfig::default();
    let mut first = map(true);
    keys_on(&mut first, &keys, false);
    let tidy = (TIDY.to_owned(), "T".to_owned());
    assert_eq!(actions(&first), [vec![tidy.clone()], vec![]]);

    let mut after = map(true);
    keys_on(&mut after, &keys, true);
    let untidy = (UNTIDY.to_owned(), "U".to_owned());
    assert_eq!(actions(&after), [vec![tidy, untidy], vec![]]);
}

#[test]
fn a_map_without_teams_has_no_such_keys() {
    let mut none = map(false);
    keys_on(&mut none, &KeysConfig::default(), true);
    assert_eq!(actions(&none), [vec![], vec![]]);
}
