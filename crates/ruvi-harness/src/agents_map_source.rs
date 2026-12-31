//! What the project's tab is drawn from: the agents, the teams and the plan
//! that the daemon says, and what this Ruvi knows by itself.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::tidy::{keys_on, set_places};
use crate::agents_map_cards::{Cards, Running, SEPARATOR, WARN, cards, span};
use crate::chat::Chats;
use crate::daemon::{Daemon, DaemonClient};
use crate::home_facts::{Place, told};
use crate::other_ruvis_join::join;
use crate::plan_view::PlanView;
use crate::roadmap_cards::{Decisions, Plan};
use crate::roadmap_import;
use crate::team_asks::ASKS_ACCESS;
use crate::team_map::Born;
use crate::team_places::Places;
use crate::waits_on_map::waits_on;

/// Why there is no map with a daemon that doesn't say what agents do.
pub const OLD_DAEMON: &str =
    "the harness's service is older than this plugin: run :Harness restart";

/// The plan of the project as it was last read.
#[derive(Default)]
pub struct KnownPlan {
    plan: Plan,
    /// How many times the daemon had changed it. None before the first time.
    changes: Option<u64>,
    /// Why it can't be read now.
    problem: Option<String>,
}

/// What the map is drawn from, besides the agents.
#[derive(Clone)]
pub struct Source {
    pub host: Host,
    pub chats: Chats,
    pub place: Place,
    pub keys: KeysConfig,
    pub places: Arc<Mutex<Places>>,
    pub plans: PlanView,
    pub undo: Arc<Mutex<Vec<Born>>>,
    pub plan: Arc<Mutex<KnownPlan>>,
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
        let known = self.known();
        let mut map = cards(
            &running,
            &known.plan,
            &needs,
            own.as_deref(),
            &self.keys,
            &mut places,
        );
        waits_on(&mut map, own.as_deref(), &running.teams, &self.keys);
        if let Some(problem) = &known.problem {
            map.summary
                .push(span(&format!("{SEPARATOR}{problem}"), WARN));
        }
        self.keep(&map.born);
        let undo = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        keys_on(&mut map, &self.keys, !undo.is_empty());
        map
    }

    /// Runs map placement on a blocking worker thread.
    pub async fn cards_async(&self, running: &Running) -> Cards {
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

    pub async fn ask(&self, pause: Duration, seen: Option<u64>) -> Result<Running, String> {
        let running = running_after(pause, &self.place.socket, seen).await?;
        self.read_plan(running.plan_changes).await;
        Ok(running)
    }

    fn known(&self) -> MutexGuard<'_, KnownPlan> {
        self.plan.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the plan of the project, unless it is known since the change
    /// number `changes`. The map shows also without it.
    async fn read_plan(&self, changes: u64) {
        let Some(root) = self.place.root.clone() else {
            return;
        };
        if self.known().changes == Some(changes) {
            return;
        }
        let socket = self.place.socket.clone();
        let source = roadmap_import::Source { root, socket };
        let read = source.read().await;
        // Without a plan there is no timeline to show them on.
        let has_tasks = read.as_ref().is_ok_and(|rows| !rows.is_empty());
        let decided = if has_tasks {
            source.decisions().await
        } else {
            Ok(Decisions::default())
        };
        let mut known = self.known();
        match read {
            Ok(rows) => {
                let problem = decided.as_ref().err();
                *known = KnownPlan {
                    problem: problem.map(|why| format!("cannot list the decisions: {why}")),
                    plan: Plan::new(rows).with(decided.unwrap_or_default()),
                    changes: Some(changes),
                }
            }
            // The plan of before stays, and the next news reads it again.
            Err(why) => known.problem = Some(format!("cannot read the plan: {why}")),
        }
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
