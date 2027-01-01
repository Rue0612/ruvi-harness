//! The key that shows everything that waits in a project or a team, on their
//! cards (harness decision `0137`).

use std::collections::HashMap;
use std::path::Path;

use ruvi_harnessd::config::KeysConfig;

use crate::agents_map_cards::{Cards, card_id, project_name};
use crate::team_list::Teams;
use crate::team_map::{team_id, team_map};
use crate::team_map_cards::action;
use crate::waits_list::Scope;

/// What the cards send for it.
pub const ALL_WAITS: &str = "all_waits";

/// What the window of a card is about, and what that is called.
pub type Scopes = HashMap<String, (Scope, String)>;

/// Gives the key to the cards of the project `own` and of its teams. Only
/// the Ruvi of a project answers what waits in it.
pub fn waits_on(map: &mut Cards, own: Option<&Path>, teams: &Teams, keys: &KeysConfig) {
    let Some(own) = own else {
        return;
    };
    let scope = |team: Option<&str>| Scope {
        root: own.to_owned(),
        team: team.map(str::to_owned),
    };
    let mut known = Scopes::from([(card_id("p", own), (scope(None), project_name(own)))]);
    for area in teams.areas.iter().filter(|area| area.repo_root == own) {
        let its = (scope(Some(&area.id)), area.name.clone());
        known.insert(team_id(own, &area.id), its.clone());
        known.insert(team_map(own, &area.id), its);
    }
    for node in &mut map.nodes {
        let id = node["id"].as_str().unwrap_or_default();
        let Some((id, its)) = known.remove_entry(id) else {
            continue;
        };
        if let Some(actions) = node["actions"].as_array_mut() {
            actions.push(action(ALL_WAITS, "all that waits", &keys.all_waits));
            map.scopes.insert(id, its);
        }
    }
}

#[cfg(test)]
#[path = "waits_on_map_tests.rs"]
mod tests;
