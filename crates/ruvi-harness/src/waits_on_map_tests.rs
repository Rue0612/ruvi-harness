use serde_json::json;

use super::*;
use crate::team_map::{team_id, team_map};

#[test]
fn the_projects_and_the_teams_cards_open_what_waits_in_them() {
    let teams: Teams = serde_json::from_value(json!({ "areas": [
        { "repoRoot": "/p", "id": "core", "name": "Core", "place": 1 },
        { "repoRoot": "/p", "id": "idle", "name": "Idle", "place": 2 },
        { "repoRoot": "/other", "id": "core", "name": "Core", "place": 1 },
    ] }))
    .unwrap();
    let own = Path::new("/p");
    let card = |id: &str| json!({ "id": id, "actions": [{ "id": "first" }] });
    let project = card_id("p", own);
    let its = |id: fn(&Path, &str) -> String, at: usize| {
        let area = &teams.areas[at];
        id(&area.repo_root, &area.id)
    };
    let (team, inside) = (its(team_id, 0), its(team_map, 0));
    let elsewhere = its(team_id, 2);
    let mut map = Cards {
        nodes: [&project, &team, &inside, &elsewhere]
            .map(|id| card(id))
            .to_vec(),
        ..Cards::default()
    };
    waits_on(&mut map, Some(own), &teams, &KeysConfig::default());
    let shown: Vec<_> = map
        .nodes
        .iter()
        .map(|node| node["actions"][1].clone())
        .collect();
    let all = json!({ "id": ALL_WAITS, "label": "all that waits", "key": "p" });
    // Only the Ruvi of the other project answers there.
    assert_eq!(shown, [all.clone(), all.clone(), all, json!(null)]);
    let about = |id: &str| {
        map.scopes
            .get(id)
            .map(|(scope, name)| (scope.team.as_deref(), &**name))
    };
    assert_eq!(about(&project), Some((None, "p")));
    assert_eq!(about(&team), Some((Some("core"), "Core")));
    assert_eq!(about(&inside), Some((Some("core"), "Core")));
    assert_eq!(map.scopes.len(), 3);

    let mut alone = Cards {
        nodes: vec![card(&project)],
        ..Cards::default()
    };
    waits_on(&mut alone, None, &teams, &KeysConfig::default());
    assert!(alone.scopes.is_empty());
}
