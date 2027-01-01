//! The requests for access in Ruvi's pending list (harness decision `0102`),
//! of agents of teams and of any other chat, and the calls that wait of the
//! agents that the project's chat opened (decision `0118`).

use std::path::Path;

use ruvi_plugin_sdk::protocol::UiPendingItem;

use crate::chat::{one_line, team_place};
use crate::chat_opened::OpenedAgents;
use crate::outcome::Agent;
use crate::team_asks;
use crate::team_list::{Access, Ask, Teams};

/// The kind of the item: something waits for the user's yes.
const KIND: &str = "permission";

/// What the list says of it.
fn text(access: &Access) -> String {
    match &access.command {
        Some(command) => format!("Changed: {command}"),
        None => format!("Asks for access: {}", access.why),
    }
}

/// Something of one agent that waits for a yes, in its chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InChat {
    pub agent: Agent,
    /// The id of the request, or the hash of the call.
    pub about: String,
}

impl InChat {
    /// Names it in the list.
    pub fn id(&self) -> String {
        let (root, agent) = &self.agent;
        one_line(&format!("{agent}/{} {}", self.about, root.display()))
    }

    /// What the list says of it: `text`, and where it is.
    fn listed(self, text: &str, place: &str) -> (UiPendingItem, Self) {
        let item = UiPendingItem {
            id: self.id(),
            kind: KIND.to_owned(),
            text: one_line(text),
            place: one_line(place),
        };
        (item, self)
    }
}

/// What the list says of each request and call of the project at `root`.
pub fn listed(teams: &Teams, opened: &OpenedAgents, root: &Path) -> Vec<(UiPendingItem, InChat)> {
    let here = teams.access.iter().filter(|one| one.repo_root == root);
    let requests = here.map(|access| {
        let agent = (access.repo_root.clone(), access.id.clone());
        let of_team = teams.task_of(&agent);
        let team = of_team.and_then(|(goal, task)| teams.team_of(goal, Some(task)));
        let place = team_place(team, &access.id);
        let about = access.request.clone();
        InChat { agent, about }.listed(&text(access), &place)
    });
    let agents = opened.of(root).agents().into_iter();
    let calls = agents.flat_map(|agent| {
        let its = (agent.repo_root, agent.id);
        let call = move |ask: Ask| {
            let about = ask.hash.clone();
            let agent = its.clone();
            InChat { agent, about }.listed(&team_asks::listed(&ask), &its.1)
        };
        agent.asks.into_iter().map(call)
    });
    requests.chain(calls).collect()
}

#[cfg(test)]
#[path = "access_waits_tests.rs"]
mod tests;
