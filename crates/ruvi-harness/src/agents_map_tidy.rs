//! The keys that tidy the project's map and put it back (decision `0056`).
//! The daemon keeps the places, so the map redraws from what it says. What
//! can be put back is kept only while this Ruvi runs.

use crate::daemon::Daemon;
use std::sync::PoisonError;

use crate::daemon::DaemonClient;
use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::Level;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::AgentsMap;
use crate::agents_map_cards::Cards;
use crate::home_facts::told;
use crate::plugin::show;
use crate::team_map::Born;
use crate::team_map_cards::action;
use crate::team_tidy::Tidy;

pub const TIDY: &str = "tidy_map";
pub const UNTIDY: &str = "untidy_map";

/// Gives every card of this Ruvi's project map the keys to tidy it, and to
/// put it back when there is something to put back.
pub fn keys_on(map: &mut Cards, keys: &KeysConfig, can_undo: bool) {
    if map.tidy.is_none() {
        return;
    }
    let tidy = action(TIDY, "tidy up", &keys.tidy_map);
    let untidy = can_undo.then(|| action(UNTIDY, "put back", &keys.untidy_map));
    let folders = &map.folders;
    let on_map = |node: &Value| {
        let is_folder = folders.iter().any(|id| node["id"] == **id);
        node["card"]["map"].is_null() && !is_folder
    };
    let of_project = map.nodes.iter_mut().filter(|node| on_map(node));
    for node in of_project {
        if let Some(actions) = node["actions"].as_array_mut() {
            actions.push(tidy.clone());
            actions.extend(untidy.clone());
        }
    }
}

/// Has the daemon keep the places `born` says, all of them or none.
pub fn set_places(socket: &Daemon, born: &Born) -> Result<(), String> {
    let params = json!({ "repoPath": born.root, "teams": born.teams, "goals": born.goals });
    let answer = DaemonClient::new(socket).call("team/set_places", &params);
    answer.map(drop).map_err(|err| told(&err))
}

/// The same, on a thread of its own, so that the plugin never waits.
async fn move_cards(socket: Daemon, born: Born) -> Result<(), String> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(set_places(&socket, &born));
    });
    rx.await.unwrap_or_else(|err| Err(err.to_string()))
}

impl AgentsMap {
    /// The project's map as drawn now, its flow and the daemon's socket.
    /// Taken, so that a second press waits for the map to be drawn again.
    fn drawn(&self) -> Option<(u64, Tidy, Daemon)> {
        let mut open = self.lock();
        let open = open.as_mut()?;
        Some((open.flow, open.tidy.take()?, open.socket.clone()))
    }

    /// Gives `tidy` back when no card moved: the map is not drawn again then,
    /// and its keys have to go on working. A map opened meanwhile is another
    /// `flow`, which keeps its own.
    fn not_moved(&self, flow: u64, tidy: Tidy) {
        if let Some(open) = self.lock().as_mut().filter(|open| open.flow == flow) {
            open.tidy.get_or_insert(tidy);
        }
    }

    /// Takes the places before the last tidy-up of cards that are still on
    /// the map of `tidy`. A team or a goal that is gone has none to go to.
    fn last(&self, tidy: &Tidy) -> Option<Born> {
        let mut undo = self.undo();
        while let Some(mut back) = undo.pop() {
            back.teams.retain(|id, _| tidy.board.teams.contains_key(id));
            back.goals.retain(|id, _| tidy.goals.contains(id));
            if !(back.teams.is_empty() && back.goals.is_empty()) {
                return Some(back);
            }
        }
        None
    }

    fn undo(&self) -> std::sync::MutexGuard<'_, Vec<Born>> {
        self.undo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Moves the few cards that make the map read best.
    pub async fn tidy(&self, host: &Host) {
        let Some((flow, tidy, socket)) = self.drawn() else {
            return;
        };
        let (found, tidy) = match tokio::task::spawn_blocking(move || (tidy.moves(), tidy)).await {
            Ok(found) => found,
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_) => return,
        };
        let Some((moved, back)) = found else {
            self.not_moved(flow, tidy);
            let message = "the map is tidy already".to_owned();
            return show(host, true, Level::Info, message).await;
        };
        // Before the daemon answers: the map may be drawn before it does.
        self.undo().push(back);
        if let Err(err) = move_cards(socket, moved).await {
            self.undo().pop();
            self.not_moved(flow, tidy);
            let message = format!("the map was not tidied: {err}");
            show(host, true, Level::Error, message).await;
        }
    }

    /// Puts the cards of the last tidy-up back.
    pub async fn untidy(&self, host: &Host) {
        let Some((flow, tidy, socket)) = self.drawn() else {
            return;
        };
        let Some(back) = self.last(&tidy) else {
            return self.not_moved(flow, tidy);
        };
        if let Err(err) = move_cards(socket, back.clone()).await {
            // Still to be put back.
            self.undo().push(back);
            self.not_moved(flow, tidy);
            let message = format!("the map was not put back: {err}");
            show(host, true, Level::Error, message).await;
        }
    }
}

#[cfg(test)]
#[path = "agents_map_tidy_tests.rs"]
mod tests;
