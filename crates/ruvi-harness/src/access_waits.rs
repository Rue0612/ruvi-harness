//! The requests for access in Ruvi's pending list (harness decision `0102`),
//! of agents of teams and of any other chat.

use std::path::Path;

use ruvi_plugin_sdk::protocol::UiPendingItem;

use crate::chat::{one_line, team_place};
use crate::team_list::{Access, Teams};

/// The kind of the item: something waits for the user's yes.
const KIND: &str = "permission";

/// What the list says of it.
fn text(access: &Access) -> String {
    match &access.command {
        Some(command) => format!("Changed: {command}"),
        None => format!("Asks for access: {}", access.why),
    }
}

/// Names `access` in the list.
fn id(access: &Access) -> String {
    let root = access.repo_root.display();
    one_line(&format!("{}/{} {root}", access.id, access.request))
}

/// What the list says of each request of the project at `root`.
pub fn listed(teams: &Teams, root: &Path) -> Vec<(UiPendingItem, Access)> {
    let here = teams.access.iter().filter(|one| one.repo_root == root);
    let item = |access: &Access| {
        let agent = (access.repo_root.clone(), access.id.clone());
        let of_team = teams.task_of(&agent);
        let team = of_team.and_then(|(goal, task)| teams.team_of(goal, Some(task)));
        UiPendingItem {
            id: id(access),
            kind: KIND.to_owned(),
            text: one_line(&text(access)),
            place: one_line(&team_place(team, &access.id)),
        }
    };
    here.map(|access| (item(access), access.clone())).collect()
}

/// The request that the list calls `item`, while it waits.
pub fn find(teams: &Teams, item: &str) -> Option<Access> {
    let mut all = teams.access.iter();
    all.find(|access| id(access) == item).cloned()
}

#[cfg(test)]
#[path = "access_waits_tests.rs"]
mod tests;
