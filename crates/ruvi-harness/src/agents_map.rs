//! The project's tab: its teams and running agents with what each works on
//! and whether it needs you, and the same work with the rest of the plan as a
//! board and a timeline (harness decisions `0023` and `0128`). The projects of
//! the other Ruvis are on the map too.
//!
//! Ruvi draws the three and moves in it. While it is open, one call at a time
//! waits in the daemon for something to change, so an idle map costs nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::{INVALID_PARAMS, Level, methods};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Notify;

pub use crate::agents_map_cards::OnMap;
use crate::agents_map_cards::{Cards, LIMIT, MODEL, NEW, OPEN, Running, WARN, project_name, span};
use crate::agents_map_changes::Shown;
use crate::chat::Chats;
use crate::home_facts::Place;
use crate::limits_view::Agent;
use crate::other_ruvis_join::Elsewhere;
use crate::plan_view::PlanView;
use crate::plugin;
use crate::roadmap_cards::{IMPORT, READ_TASK, columns, stages};
use crate::roadmap_keep::{FreeTask, KEEP, Keeps, Work};
use crate::team_list::OnTeam;
use crate::team_map_cards::{ALL_TEAMS, OPEN_FOLDER, STEPS};
use crate::waits_list::Scope;
use crate::waits_on_map::{ALL_WAITS, Scopes};

/// The tab's title.
const TITLE: &str = "Project";
/// What Ruvi calls its first view, beside the board and the timeline.
const MAP_NAME: &str = "Teams";
/// Changes this close together show at once.
pub const GROUPED: Duration = Duration::from_millis(200);
/// How long the open map waits to look for a daemon that stopped.
pub const RETRY: Duration = Duration::from_secs(5);
/// Why no map opens in a Ruvi without its folders.
const OLD_RUVI: &str = "this Ruvi can't open a folder on a map (Ruvi decision 0140); update it";
/// The open map.
struct Open {
    flow: u64,
    /// The agent of each card.
    agents: HashMap<String, OnMap>,
    /// The folder of each project of another Ruvi.
    elsewhere: HashMap<PathBuf, String>,
    /// What each other card of those projects is about.
    there: HashMap<String, Elsewhere>,
    /// The goal or the task of each card of a team.
    teams: HashMap<String, OnTeam>,
    /// What the window of a card with the key for what waits is about.
    scopes: Scopes,
    /// All the text of the task of each card.
    tasks: HashMap<String, String>,
    /// What each task of a goal does, by the goal's card.
    steps: HashMap<String, String>,
    /// What the cards with work can be in the plan.
    keeps: Keeps,
    /// The file of each card that is a decision.
    decisions: HashMap<String, PathBuf>,
}

/// What the user chose on the map.
#[derive(Debug, PartialEq, Eq)]
pub enum Chosen {
    /// Start an agent.
    New,
    /// List all the teams of the project.
    Teams,
    /// Copy the tasks of `TASKS.md` to the plan.
    Import,
    /// Show all this text of a task or of a goal's tasks.
    Read(String),
    /// Show everything that waits in this project or team, called so.
    Waits(Scope, String),
    /// Open this file, of a decision.
    File(PathBuf),
    /// Put this work in the plan, or give it another task.
    Keep(Work, Vec<FreeTask>),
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
    /// What the user read of each plan. The map marks it.
    pub plans: PlanView,
}

#[derive(Deserialize)]
struct FlowRef {
    flow: u64,
}

/// An update with the whole map.
fn whole(flow: u64, map: &Cards, summary: &[Value]) -> Value {
    json!({ "flow": flow, "nodes": map.nodes, "edges": map.edges, "summary": summary,
        "folders": map.folders, "mapFolders": map.map_folders })
}

async fn go_to_card(host: &Host, params: &Value) {
    let went = host.request::<_, Value>(methods::UI_FLOW_FOCUS, params);
    if let Err(err) = went.await {
        eprintln!("ruvi-harness: cannot go to the card: {}", err.message);
    }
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
            let far = |on: &OnTeam| (id(on) != id(about), on.task.is_some());
            let card = cards.min_by_key(|(card, on)| (far(on), (*card).clone()));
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
            let its = |on: &OnMap| on.repo_root == root && on.id == id;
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
            let mut cards = open.there.iter();
            let its = |on: &Elsewhere| on.card() == (project, id);
            let agent = cards.find(|(_, on)| id.is_some() && its(on));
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
            plans: self.plans.clone(),
            plan: Arc::default(),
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
            "mapName": MAP_NAME,
            "columns": columns(),
            "stages": stages(),
            "nodes": map.nodes,
            "edges": map.edges,
            "summary": map.summary,
            "folders": map.folders,
            "mapFolders": map.map_folders,
            "active": map.first,
        });
        let FlowRef { flow } = host.request(methods::UI_FLOW_OPEN, &params).await.map_err(
            |HostError { code, message }| match code {
                INVALID_PARAMS if message.contains(OPEN_FOLDER) => {
                    (Level::Error, OLD_RUVI.to_owned())
                }
                _ => (Level::Error, format!("cannot open the map: {message}")),
            },
        )?;
        let shown = Shown::new(whole(flow, &map, &map.summary));
        *self.lock() = Some(Open {
            flow,
            agents: map.agents,
            elsewhere: map.elsewhere,
            there: map.there,
            teams: map.teams,
            tasks: map.tasks,
            scopes: map.scopes,
            steps: map.steps,
            keeps: map.keeps,
            decisions: map.decisions,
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
        let problem = problem.map(|problem| vec![span(problem, WARN)]);
        let update = whole(flow, &map, problem.as_ref().unwrap_or(&map.summary));
        let closed = {
            let mut open = self.lock();
            let Some(open) = open.as_mut().filter(|open| open.flow == flow) else {
                return false;
            };
            (open.agents, open.teams, open.steps) = (map.agents, map.teams, map.steps);
            (open.there, open.tasks) = (map.there, map.tasks);
            open.scopes = map.scopes;
            (open.keeps, open.decisions) = (map.keeps, map.decisions);
            let was = std::mem::replace(&mut open.elsewhere, map.elsewhere);
            let gone = was
                .into_keys()
                .filter(|root| !open.elsewhere.contains_key(root));
            gone.collect::<Vec<_>>()
        };
        shown.send(&source.host, update).await;
        // Its folder went, maybe with the user in it.
        for project in closed {
            let said = format!("The Ruvi of `{}` closed", project_name(&project));
            plugin::show(&source.host, true, Level::Info, said).await;
        }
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
        if let Some(elsewhere) = open.there.get(node) {
            return Some(match action {
                OPEN => Chosen::Elsewhere(elsewhere.clone()),
                _ => Chosen::Nothing,
            });
        }
        Some(
            match (action, open.agents.get(node), open.teams.get(node)) {
                (NEW, ..) => Chosen::New,
                (ALL_TEAMS, ..) => Chosen::Teams,
                (ALL_WAITS, ..) => {
                    let its = open.scopes.get(node).cloned();
                    its.map_or(Chosen::Nothing, |(scope, name)| Chosen::Waits(scope, name))
                }
                (IMPORT, ..) => Chosen::Import,
                (READ_TASK, ..) => {
                    let text = open.tasks.get(node).cloned();
                    text.map_or(Chosen::Nothing, Chosen::Read)
                }
                (STEPS, ..) => {
                    let text = open.steps.get(node).cloned();
                    text.map_or(Chosen::Nothing, Chosen::Read)
                }
                (KEEP, ..) => {
                    let work = open.keeps.works.get(node).cloned();
                    work.map_or(Chosen::Nothing, |work| {
                        Chosen::Keep(work, open.keeps.free.clone())
                    })
                }
                (OPEN, None, None) => {
                    let file = open.decisions.get(node).cloned();
                    file.map_or(Chosen::Nothing, Chosen::File)
                }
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

#[path = "agents_map_source.rs"]
mod source;
use source::Source;
pub use source::{running, running_after};

#[cfg(test)]
#[path = "agents_map_tests.rs"]
mod tests;
