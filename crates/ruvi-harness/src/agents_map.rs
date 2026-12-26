//! The map of agents in its tab: every running agent of every project, what
//! it works on and whether it needs you (harness decision `0023`, Ruvi
//! decision 0042).
//!
//! Ruvi draws it and moves in it. While it is open, one call at a time waits
//! in the daemon for something to change, so an idle map costs nothing.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::config::KeysConfig;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};

pub use crate::agents_map_cards::OnMap;
use crate::agents_map_cards::{CANCEL, Cards, MUTED, NEW, OPEN, Running, STOP, cards};
use crate::chat::Chats;
use crate::home_facts::{Place, told};
use crate::host::{Host, HostError};
use crate::protocol::{INVALID_PARAMS, Level, methods};

/// The tab's title.
const TITLE: &str = "Harness map";
/// Changes this close together show at once.
const GROUPED: Duration = Duration::from_millis(200);
/// How long the open map waits to look for a daemon that stopped.
const RETRY: Duration = Duration::from_secs(5);
/// Why no map opens in a Ruvi without its layout.
const OLD_RUVI: &str = "this Ruvi version does not support the Agent Map; update Ruvi";
/// Why there is no map with a daemon that doesn't say what agents do.
const OLD_DAEMON: &str =
    "this ruvi-harnessd doesn't say what agents do; update it and start it again";

/// The open map.
struct Open {
    flow: u64,
    /// The agent of each agent card.
    agents: HashMap<String, OnMap>,
    /// The repository root of each project card.
    projects: HashMap<String, PathBuf>,
}

/// What the user chose on the map.
#[derive(Debug, PartialEq, Eq)]
pub enum Chosen {
    /// Start an agent on the selected project (or current window's project if `None`).
    New(Option<PathBuf>),
    /// Open this one's chat.
    Agent(OnMap),
    /// Cancel this agent's running turn.
    Cancel(OnMap),
    /// Stop this agent.
    Stop(OnMap),
    /// A card that is gone.
    Nothing,
}

/// The plugin's map: one at a time, or none.
#[derive(Clone, Default)]
pub struct AgentsMap {
    open: Arc<Mutex<Option<Open>>>,
    /// Told when the map closes.
    closing: Arc<Notify>,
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
}

impl Source {
    fn cards(&self, running: &Running) -> Cards {
        let root = self.place.root.as_ref();
        let own = root.map(|r| r.canonicalize().unwrap_or_else(|_| r.clone()));
        cards(running, &self.chats.needs(), own.as_deref(), &self.keys)
    }

    /// Asks the daemon for the agents, or for the next change after `seen`.
    /// A thread of its own waits, so that it never keeps the plugin running.
    async fn ask(&self, seen: Option<u64>) -> Result<Running, String> {
        let client = DaemonClient::new(&self.place.socket);
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let params = seen.map_or(Value::Null, |seen| json!({ "seen": seen }));
            let answer = client.call("agent/list", &params);
            let running = answer.map_err(|err| told(&err)).and_then(|answer| {
                serde_json::from_value(answer).map_err(|_| OLD_DAEMON.to_owned())
            });
            let _ = tx.send(running);
        });
        rx.await.unwrap_or_else(|err| Err(err.to_string()))
    }
}

impl AgentsMap {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the map, or goes to the open one. `keys` configures its card
    /// action keys.
    pub async fn open(
        &self,
        host: &Host,
        chats: Chats,
        place: Place,
        keys: KeysConfig,
    ) -> Result<(), (Level, String)> {
        let open = self.lock().as_ref().map(|open| open.flow);
        if let Some(flow) = open {
            let focus = json!({ "flow": flow });
            let went = host.request::<_, Value>(methods::UI_FLOW_FOCUS, &focus);
            if went.await.is_ok() {
                return Ok(());
            }
        }
        let source = Source {
            host: host.clone(),
            chats,
            place,
            keys,
        };
        let running = source.ask(None).await.map_err(|err| (Level::Warn, err))?;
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
        let agents = map.agents;
        let projects = map.projects;
        *self.lock() = Some(Open {
            flow,
            agents,
            projects,
        });
        tokio::spawn(self.clone().follow(source, flow, running));
        Ok(())
    }

    /// Shows every change until map `flow` closes.
    async fn follow(self, source: Source, flow: u64, mut running: Running) {
        let mut shown = Value::Null;
        let mut problem = None;
        loop {
            {
                let next = source.ask(problem.is_none().then_some(running.seen));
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
                        () = source.chats.news().notified() => continue,
                        () = self.closing.notified() => continue,
                    };
                    match answer {
                        Ok(answer) => (running, problem) = (answer, None),
                        Err(err) => problem = Some(err),
                    }
                    break;
                }
            }
            let pause = if problem.is_some() { RETRY } else { GROUPED };
            tokio::time::sleep(pause).await;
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
        shown: &mut Value,
    ) -> bool {
        let map = source.cards(running);
        let summary = problem.map_or(map.summary, |problem| {
            vec![json!({ "text": problem, "style": "warn" })]
        });
        let update = json!({
            "flow": flow,
            "nodes": map.nodes,
            "edges": map.edges,
            "summary": summary,
        });
        {
            let mut open = self.lock();
            let Some(open) = open.as_mut().filter(|open| open.flow == flow) else {
                return false;
            };
            open.agents = map.agents;
            open.projects = map.projects;
        }
        if update == *shown {
            return true;
        }
        let sent = source
            .host
            .request::<_, Value>(methods::UI_FLOW_UPDATE, &update);
        if let Err(err) = sent.await {
            eprintln!("ruvi-harness: cannot update the map: {err}");
        }
        *shown = update;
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
        let node = params["node"].as_str();
        let agent = node.and_then(|id| open.agents.get(id));
        let project = node.and_then(|id| open.projects.get(id));
        Some(match (params["action"].as_str(), agent) {
            (Some(NEW), Some(agent)) => Chosen::New(Some(agent.repo_root.clone())),
            (Some(NEW), None) => Chosen::New(project.cloned()),
            (Some(OPEN), Some(agent)) => Chosen::Agent(agent.clone()),
            (Some(CANCEL), Some(agent)) => Chosen::Cancel(agent.clone()),
            (Some(STOP), Some(agent)) => Chosen::Stop(agent.clone()),
            _ => Chosen::Nothing,
        })
    }
}

#[cfg(test)]
#[path = "agents_map_tests.rs"]
mod tests;
