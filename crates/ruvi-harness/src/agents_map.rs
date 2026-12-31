//! The map of agents in its tab: every running agent of every project, what
//! it works on and whether it needs you (harness decision `0023`, Ruvi
//! decision 0042).
//!
//! Ruvi draws it and moves in it. While it is open, one call at a time waits
//! in the daemon for something to change, so an idle map costs nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::daemon::{Daemon, DaemonClient};
use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::{INVALID_PARAMS, Level, methods};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};

pub use crate::agents_map_cards::OnMap;
use crate::agents_map_cards::{Cards, LIMIT, MODEL, MUTED, NEW, OPEN, Running, WARN, cards, span};
use crate::agents_map_changes::Shown;
use crate::chat::Chats;
use crate::home_facts::{Place, told};
use crate::limits_view::Agent;
use crate::other_ruvis_join::{Elsewhere, join};
use crate::plan_view::PlanView;
use crate::team_asks::ASKS_ACCESS;
use crate::team_list::OnTeam;
use crate::team_map::Born;
use crate::team_map_cards::ALL_TEAMS;
use crate::team_places::Places;
use crate::team_tidy::Tidy;

/// The tab's title.
const TITLE: &str = "Harness map";
/// Changes this close together show at once.
pub const GROUPED: Duration = Duration::from_millis(200);
/// How long the open map waits to look for a daemon that stopped.
pub const RETRY: Duration = Duration::from_secs(5);
/// Why no map opens in a Ruvi without its layout.
const OLD_RUVI: &str = "this Ruvi has no map of agents (Ruvi decision 0042); update it";
/// Why there is no map with a daemon that doesn't say what agents do.
const OLD_DAEMON: &str = "the harness's service is older than this plugin: run :Harness restart";

/// The open map.
struct Open {
    flow: u64,
    /// The agent of each card.
    agents: HashMap<String, OnMap>,
    /// The card of each project of another Ruvi.
    elsewhere: HashMap<PathBuf, String>,
    /// The goal or the task of each card of a team.
    teams: HashMap<String, OnTeam>,
    /// The project's map, to tidy it, and the daemon that keeps its places.
    tidy: Option<Tidy>,
    socket: Daemon,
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
    /// Say in which Ruvi this is.
    Elsewhere(Elsewhere),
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
}

#[derive(Deserialize)]
struct FlowRef {
    flow: u64,
}

/// What the map is drawn from, besides the agents.
#[derive(Clone)]
struct Source {
    host: Host,
    chats: Chats,
    place: Place,
    keys: KeysConfig,
    places: Arc<Mutex<Places>>,
    plans: PlanView,
    undo: Arc<Mutex<Vec<Born>>>,
}

/// An update with the whole map.
fn whole(flow: u64, nodes: &[Value], edges: &[Value], summary: &[Value]) -> Value {
    json!({ "flow": flow, "nodes": nodes, "edges": edges, "summary": summary })
}

impl Source {
    fn cards(&self, mut running: Running) -> Cards {
        let root = self.place.root.as_ref();
        let own = root.map(|r| r.canonicalize().unwrap_or_else(|_| r.clone()));
        let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        let mut needs = self.chats.needs();
        for one in &running.teams.access {
            let agent = (one.repo_root.clone(), one.id.clone());
            needs.entry(agent).or_insert_with(|| ASKS_ACCESS.to_owned());
        }
        self.plans.mark(&mut running.teams);
        let others = self.place.others.projects(own.as_deref());
        join(&mut running, others);
        let mut map = cards(&running, &needs, own.as_deref(), &self.keys, &mut places);
        self.keep(&map.born);
        let undo = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        keys_on(&mut map, &self.keys, !undo.is_empty());
        map
    }

    /// Runs map placement on a blocking worker thread.
    async fn cards_async(&self, running: &Running) -> Cards {
        let (source, running) = (self.clone(), running.clone());
        match tokio::task::spawn_blocking(move || source.cards(running)).await {
            Ok(map) => map,
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_) => Cards::default(),
        }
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

    async fn ask(&self, pause: Duration, seen: Option<u64>) -> Result<Running, String> {
        running_after(pause, &self.place.socket, seen).await
    }
}

/// Asks the daemon for the agents, or for the next change after `seen`.
/// A thread of its own waits, so that it never keeps the plugin running.
pub async fn running(socket: &Daemon, seen: Option<u64>) -> Result<Running, String> {
    let client = DaemonClient::new(socket);
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let params = seen.map_or(Value::Null, |seen| json!({ "seen": seen }));
        let answer = client.call("agent/list", &params);
        let running = answer
            .map_err(|err| told(&err))
            .and_then(|answer| serde_json::from_value(answer).map_err(|_| OLD_DAEMON.to_owned()));
        let _ = tx.send(running);
    });
    rx.await.unwrap_or_else(|err| Err(err.to_string()))
}

async fn go_to_card(host: &Host, params: &Value) {
    let went = host.request::<_, Value>(methods::UI_FLOW_FOCUS, params);
    if let Err(err) = went.await {
        eprintln!("ruvi-harness: cannot go to the card: {}", err.message);
    }
}

/// Like [`running`], after a `pause`. Meanwhile the caller can go on showing
/// what it hears from elsewhere.
pub async fn running_after(
    pause: Duration,
    socket: &Daemon,
    seen: Option<u64>,
) -> Result<Running, String> {
    tokio::time::sleep(pause).await;
    running(socket, seen).await
}

impl AgentsMap {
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
        go_to_card(host, &params).await;
    }

    /// Goes to the card of the agent `id` of the project at `root`, if the
    /// map has one: an agent that rests has none.
    pub async fn go_to_agent(&self, host: &Host, root: &Path, id: &str) {
        let params = {
            let open = self.lock();
            let mut agents = open.iter().flat_map(|open| &open.agents);
            let its = |on: &OnMap| !on.elsewhere && on.repo_root == root && on.id == id;
            let Some((card, _)) = agents.find(|(_, on)| its(on)) else {
                return;
            };
            json!({ "flow": open.as_ref().map(|open| open.flow), "node": card })
        };
        go_to_card(host, &params).await;
    }

    /// Goes to the card of what is in another Ruvi, or to its project's.
    pub async fn go_elsewhere(&self, host: &Host, to: &Elsewhere) {
        let params = {
            let open = self.lock();
            let Some(open) = open.as_ref() else {
                return;
            };
            let (project, id) = to.card();
            let mut agents = open.agents.iter();
            let its = |on: &OnMap| on.repo_root == project && Some(&*on.id) == id;
            let agent = agents.find(|(_, on)| on.elsewhere && its(on));
            let card = agent.map(|(card, _)| card.clone());
            let card = card.or_else(|| open.elsewhere.get(project).cloned());
            json!({ "flow": open.flow, "node": card })
        };
        if !params["node"].is_null() {
            go_to_card(host, &params).await;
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
        let running = source
            .ask(Duration::ZERO, None)
            .await
            .map_err(|err| (Level::Warn, err))?;
        let map = source.cards_async(&running).await;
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
        let shown = Shown::new(
            whole(flow, &map.nodes, &map.edges, &map.summary),
            map.placed,
        );
        *self.lock() = Some(Open {
            flow,
            agents: map.agents,
            elsewhere: map.elsewhere,
            teams: map.teams,
            tidy: map.tidy,
            socket: source.place.socket.clone(),
        });
        tokio::spawn(self.clone().follow(source, flow, running, shown));
        Ok(())
    }

    /// Shows every change until map `flow` closes.
    async fn follow(self, source: Source, flow: u64, mut running: Running, mut shown: Shown) {
        // What the map shows by itself must not start a daemon.
        let mut source = source;
        source.place.socket = source.place.socket.passive();
        let mut problem = None;
        let mut heard = source.chats.news().listen();
        loop {
            {
                let late = problem.as_ref().map_or(Duration::ZERO, |_| RETRY);
                let next = source.ask(late, problem.is_none().then_some(running.seen));
                tokio::pin!(next);
                // Shows what this Ruvi knows while the daemon has no news.
                loop {
                    if !self
                        .show(&source, flow, &running, problem.as_deref(), &mut shown)
                        .await
                    {
                        return;
                    }
                    let answer = tokio::select! {
                        answer = &mut next => answer,
                        _ = heard.changed() => continue,
                        () = self.closing.notified() => continue,
                    };
                    match answer {
                        Ok(answer) => (running, problem) = (answer, None),
                        Err(err) => problem = Some(err),
                    }
                    break;
                }
            }
            if problem.is_none() {
                tokio::time::sleep(GROUPED).await;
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
        let map = source.cards_async(running).await;
        let summary = problem.map_or(map.summary, |problem| vec![span(problem, WARN)]);
        let update = whole(flow, &map.nodes, &map.edges, &summary);
        {
            let mut open = self.lock();
            let Some(open) = open.as_mut().filter(|open| open.flow == flow) else {
                return false;
            };
            (open.agents, open.teams, open.tidy) = (map.agents, map.teams, map.tidy);
            open.elsewhere = map.elsewhere;
        }
        shown.send(&source.host, update, map.placed).await;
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
        let elsewhere = open.agents.get(node).and_then(Elsewhere::of);
        if let Some(elsewhere) = elsewhere.filter(|_| action != TIDY && action != UNTIDY) {
            return Some(match action {
                OPEN => Chosen::Elsewhere(elsewhere),
                _ => Chosen::Nothing,
            });
        }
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
                    let id = team.task.as_ref().and_then(|task| task.agent.clone());
                    id.map_or(Chosen::Nothing, |id| {
                        Chosen::Model(OnModel {
                            root: team.root.clone(),
                            id,
                            in_team: true,
                        })
                    })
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
