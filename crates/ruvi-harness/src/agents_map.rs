//! The map of agents in its tab: every running agent of every project, what
//! it works on and whether it needs you (harness decision `0023`, Ruvi
//! decision 0042).
//!
//! Ruvi draws it and moves in it. While it is open, one call at a time waits
//! in the daemon for something to change, so an idle map costs nothing.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::{INVALID_PARAMS, Level, methods};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::agent_list_watcher::{AgentListSubscription, AgentListWatcher};
pub use crate::agents_map_cards::OnMap;
use crate::agents_map_cards::{Cards, LIMIT, MODEL, MUTED, NEW, OPEN, Running, cards};
use crate::agents_map_changes::changes;
use crate::chat::Chats;
use crate::home_facts::{Place, told};
use crate::limits_view::Agent;
use crate::plan_view::PlanView;
use crate::team_list::OnTeam;
use crate::team_map::Born;
use crate::team_map_cards::ALL_TEAMS;
use crate::team_places::Places;
use crate::team_tidy::Tidy;

/// The tab's title.
const TITLE: &str = "Harness map";
/// Why no map opens in a Ruvi without its layout.
const OLD_RUVI: &str = "this Ruvi has no map of agents (Ruvi decision 0042); update it";

/// The open map.
struct Open {
    flow: u64,
    /// The agent of each card.
    agents: HashMap<String, OnMap>,
    /// The goal or the task of each card of a team.
    teams: HashMap<String, OnTeam>,
    /// The project's map, to tidy it, and the daemon that keeps its places.
    tidy: Option<Tidy>,
    socket: PathBuf,
}

/// What the user chose on the map.
#[derive(Debug, PartialEq, Eq)]
pub enum Chosen {
    /// Start an agent.
    New,
    /// List all the teams of the project.
    Teams,
    /// Move the cards that make the map read best.
    Tidy,
    /// Put them back.
    Untidy,
    /// Open this one's chat.
    Agent(OnMap),
    /// Change the model of an agent.
    Model(OnModel),
    /// Change the spending limits of an agent.
    Limit(Agent),
    /// Do this with a goal or a task.
    Team(Box<OnTeam>, Wish),
    /// A card that is gone.
    Nothing,
}

/// The agent whose model a card asks to change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnModel {
    pub root: PathBuf,
    pub id: String,
    /// It does a task of a team, so another agent can't take its place.
    pub in_team: bool,
}

/// What to do with a goal or a task.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    pub action: String,
    /// What the user wrote, for an action that asks for it.
    pub text: String,
}

/// The plugin's map: one at a time, or none.
#[derive(Clone, Default)]
pub struct AgentsMap {
    open: Arc<Mutex<Option<Open>>>,
    /// Told when the map closes.
    closing: Arc<Notify>,
    /// Where each card of the teams is. A closed map keeps it.
    places: Arc<Mutex<Places>>,
    /// What the user read of each plan. The map marks it.
    pub plans: PlanView,
    /// The places before each tidy-up, to put them back.
    undo: Arc<Mutex<Vec<Born>>>,
    /// Shared `agent/list` watcher.
    watcher: AgentListWatcher,
}

#[derive(Deserialize)]
struct FlowRef {
    flow: u64,
}

/// What the map is drawn from, besides the agents.
struct Source {
    host: Host,
    chats: Chats,
    place: Place,
    keys: KeysConfig,
    places: Arc<Mutex<Places>>,
    plans: PlanView,
    undo: Arc<Mutex<Vec<Born>>>,
}

/// What Ruvi shows.
struct Shown {
    /// The whole map, as an update.
    update: Value,
    /// Its cards say where they go.
    placed: bool,
}

/// An update with the whole map.
fn whole(flow: u64, nodes: &[Value], edges: &[Value], summary: &[Value]) -> Value {
    json!({ "flow": flow, "nodes": nodes, "edges": edges, "summary": summary })
}

impl Source {
    fn cards(&self, running: &Running) -> Cards {
        let root = self.place.root.as_ref();
        let own = root.map(|r| r.canonicalize().unwrap_or_else(|_| r.clone()));
        let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        let needs = self.chats.needs();
        let mut running = running.clone();
        self.plans.mark(&mut running.teams);
        let mut map = cards(&running, &needs, own.as_deref(), &self.keys, &mut places);
        self.keep(&map.born);
        let undo = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        keys_on(&mut map, &self.keys, !undo.is_empty());
        map
    }

    /// Has the daemon keep the places picked for new cards. A thread of its
    /// own waits for the answer, so that the map never does.
    fn keep(&self, born: &[Born]) {
        for born in born {
            let (socket, born) = (self.place.socket.clone(), born.clone());
            std::thread::spawn(move || {
                if let Err(err) = set_places(&socket, &born) {
                    eprintln!("ruvi-harness: the places of the map are not kept: {err}");
                }
            });
        }
    }
}

impl AgentsMap {
    /// Creates a map sharing `watcher` with other plugin views.
    pub fn with_watcher(watcher: AgentListWatcher) -> Self {
        Self {
            watcher,
            ..Self::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Goes to the open map. `false` when there is none.
    pub async fn focus(&self, host: &Host) -> bool {
        let open = self.lock().as_ref().map(|open| open.flow);
        let Some(flow) = open else {
            return false;
        };
        let focus = json!({ "flow": flow });
        let went = host.request::<_, Value>(methods::UI_FLOW_FOCUS, &focus);
        went.await.is_ok()
    }

    /// Goes to the card of `about` on the open map, or to that of its goal.
    pub async fn go_to(&self, host: &Host, about: &OnTeam) {
        let params = {
            let open = self.lock();
            let Some(open) = open.as_ref() else {
                return;
            };
            let id = |on: &OnTeam| on.task.as_ref().map(|task| task.id.clone());
            let cards = open.teams.iter().filter(|(_, on)| on.goal == about.goal);
            // The same card may be on two maps: always go to the same one.
            let card = cards.min_by_key(|(card, on)| (id(on) != id(about), (*card).clone()));
            let Some((card, _)) = card else {
                return;
            };
            json!({ "flow": open.flow, "node": card })
        };
        if let Err(err) = host
            .request::<_, Value>(methods::UI_FLOW_FOCUS, &params)
            .await
        {
            eprintln!("ruvi-harness: cannot go to the card: {}", err.message);
        }
    }

    /// Opens the map, or goes to the open one. `keys` has those of
    /// its cards.
    pub async fn open(
        &self,
        host: &Host,
        chats: Chats,
        place: Place,
        keys: &KeysConfig,
    ) -> Result<(), (Level, String)> {
        if self.focus(host).await {
            return Ok(());
        }
        let source = Source {
            host: host.clone(),
            chats,
            place,
            keys: keys.clone(),
            places: Arc::clone(&self.places),
            plans: self.plans.clone(),
            undo: Arc::clone(&self.undo),
        };
        let mut sub = self.watcher.subscribe(source.place.socket.clone());
        let running = sub.initial().await.map_err(|err| (Level::Warn, err))?;
        let map = source.cards(&running);
        let params = json!({
            "title": TITLE,
            "layout": "around",
            "mode": "map",
            "nodes": map.nodes,
            "edges": map.edges,
            "summary": map.summary,
            "active": map.first,
        });
        let FlowRef { flow } = host.request(methods::UI_FLOW_OPEN, &params).await.map_err(
            |HostError { code, message }| match code {
                INVALID_PARAMS if message.contains(MUTED) => (Level::Error, OLD_RUVI.to_owned()),
                _ => (Level::Error, format!("cannot open the map: {message}")),
            },
        )?;
        let shown = Shown {
            update: whole(flow, &map.nodes, &map.edges, &map.summary),
            placed: map.placed,
        };
        *self.lock() = Some(Open {
            flow,
            agents: map.agents,
            teams: map.teams,
            tidy: map.tidy,
            socket: source.place.socket.clone(),
        });
        tokio::spawn(self.clone().follow(source, flow, running, shown, sub));
        Ok(())
    }

    /// Shows every change until map `flow` closes.
    async fn follow(
        self,
        source: Source,
        flow: u64,
        mut running: Running,
        mut shown: Shown,
        mut sub: AgentListSubscription,
    ) {
        let mut problem = None;
        let mut heard = source.chats.news().listen();
        loop {
            if !self
                .show(&source, flow, &running, problem.as_deref(), &mut shown)
                .await
            {
                return;
            }
            tokio::select! {
                changed = sub.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if let Some(answer) = sub.latest() {
                        match answer {
                            Ok(answer) => (running, problem) = (answer, None),
                            Err(err) => problem = Some(err),
                        }
                    }
                }
                _ = heard.changed() => {}
                () = self.closing.notified() => {}
            }
        }
    }

    /// Sends the map when it is not what is `shown` already. `false` once
    /// it is closed.
    async fn show(
        &self,
        source: &Source,
        flow: u64,
        running: &Running,
        problem: Option<&str>,
        shown: &mut Shown,
    ) -> bool {
        let map = source.cards(running);
        let summary = problem.map_or(map.summary, |problem| {
            vec![json!({ "text": problem, "style": "warn" })]
        });
        let update = whole(flow, &map.nodes, &map.edges, &summary);
        {
            let mut open = self.lock();
            let Some(open) = open.as_mut().filter(|open| open.flow == flow) else {
                return false;
            };
            (open.agents, open.teams, open.tidy) = (map.agents, map.teams, map.tidy);
        }
        if update == shown.update {
            return true;
        }
        // The cards of the older map have no place of their own, so it goes
        // whole.
        let news = if shown.placed && map.placed {
            changes(&shown.update, &update)
        } else {
            update.clone()
        };
        let sent = source
            .host
            .request::<_, Value>(methods::UI_FLOW_UPDATE, &news);
        let sent = sent.await;
        if let Err(err) = &sent {
            eprintln!("ruvi-harness: cannot update the map: {err}");
        }
        *shown = Shown {
            update,
            // Whole the next time, whatever Ruvi has now.
            placed: map.placed && sent.is_ok(),
        };
        true
    }

    /// Takes a `ui/flow/closed`.
    pub fn closed(&self, params: &Value) {
        let mut open = self.lock();
        if open.take_if(|open| params["flow"] == open.flow).is_some() {
            self.closing.notify_one();
        }
    }

    /// What a `ui/flow/action` chose, when it is the map's.
    pub fn action(&self, params: &Value) -> Option<Chosen> {
        let open = self.lock();
        let open = open.as_ref().filter(|open| params["flow"] == open.flow)?;
        let node = params["node"].as_str().unwrap_or_default();
        let action = params["action"].as_str().unwrap_or_default();
        Some(
            match (action, open.agents.get(node), open.teams.get(node)) {
                (NEW, ..) => Chosen::New,
                (ALL_TEAMS, ..) => Chosen::Teams,
                (TIDY, ..) => Chosen::Tidy,
                (UNTIDY, ..) => Chosen::Untidy,
                (OPEN, Some(agent), _) => Chosen::Agent(agent.clone()),
                (MODEL, Some(agent), _) => Chosen::Model(OnModel {
                    root: agent.repo_root.clone(),
                    id: agent.id.clone(),
                    in_team: false,
                }),
                (MODEL, None, Some(team)) => {
                    let agent = team.task.as_ref().and_then(|task| task.agent.clone());
                    match agent {
                        Some(id) => Chosen::Model(OnModel {
                            root: team.root.clone(),
                            id,
                            in_team: true,
                        }),
                        None => Chosen::Nothing,
                    }
                }
                (LIMIT, Some(agent), _) => Chosen::Limit(Agent {
                    root: agent.repo_root.clone(),
                    id: agent.id.clone(),
                }),
                (LIMIT, None, Some(team)) => {
                    let id = team.task.as_ref().and_then(|task| task.agent.clone());
                    id.map_or(Chosen::Nothing, |id| {
                        Chosen::Limit(Agent {
                            root: team.root.clone(),
                            id,
                        })
                    })
                }
                (_, _, Some(team)) => {
                    let wish = Wish {
                        action: action.to_owned(),
                        text: params["text"].as_str().unwrap_or_default().to_owned(),
                    };
                    Chosen::Team(Box::new(team.clone()), wish)
                }
                _ => Chosen::Nothing,
            },
        )
    }
}

#[path = "agents_map_tidy.rs"]
mod tidy;
use tidy::{TIDY, UNTIDY, keys_on, set_places};

#[cfg(test)]
#[path = "agents_map_tests.rs"]
mod tests;
