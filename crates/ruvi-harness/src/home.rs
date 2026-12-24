//! The home tab: write what you want, and a new agent starts on it in its
//! own chat (harness decision `0022`, Ruvi decision 0041).
//!
//! Ruvi draws it. The plugin sends all it shows on every change, in order,
//! and what it shows is real: the agents in the config, the mode, and how
//! many worktrees the project has. Ruvi itself counts what waits for you.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::config::{HarnessConfig, KeysConfig};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::chat::{self, Chats, Start, Target};
use crate::home_logo::{Frame, frames, logo};
use crate::host::{Host, HostError};
use crate::mode::{Mode, SWITCH_MODE};
use crate::protocol::{
    InputClosedParams, InputOpenParams, InputOpenResult, InputSubmitParams, Level,
    METHOD_NOT_FOUND, TabOpenResult, methods,
};
use crate::protocol_home::{
    HomeActionParams, HomeItem, HomeItemKind, HomeOpenParams, HomeUpdateParams, InputKeyParams,
    InputRestoreParams, Span, Style, ViewKey, methods as home_methods,
};

/// The tab's title.
const TITLE: &str = "Harness";
/// Shown, dimmed, while the box is empty.
const PLACEHOLDER: &str = "What should the agent do?";
/// What the box sends for the key that goes to the next agent.
const SWITCH_AGENT: &str = "agent";
/// What the menu sends for its worktrees line.
pub const WORKTREES: &str = "worktrees";
/// Between the mode and the agent.
const SEPARATOR: &str = " · ";
/// In the place of the agent when the config has none that can start.
const NO_AGENT: &str = "no agent in config.toml";
/// Why nothing starts without an agent.
const NO_AGENT_ERROR: &str =
    "No agent to start: add one to [plugin.ruvi-harness.config.agents] in config.toml.";
/// Why nothing starts outside a project.
const NO_PROJECT_ERROR: &str = "No project is open: start Ruvi inside a Git repository.";
/// Why the home doesn't open in a Ruvi without it.
const OLD_RUVI: &str = "this Ruvi has no home tab (Ruvi decision 0041); update it";
/// The kind of agent that never starts (harness decision `0017`).
const ACP: &str = "acp";

/// Where the home's agents work and where the daemon listens.
#[derive(Clone, Debug)]
pub struct Place {
    /// The project, when one is open.
    pub root: Option<PathBuf>,
    /// The plugin's data directory.
    pub data_dir: PathBuf,
    /// `daemon.sock`.
    pub socket: PathBuf,
}

/// What the daemon says about the project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Facts {
    /// Agents that can start, by id.
    agents: Vec<String>,
    /// The one started last.
    last: Option<String>,
    worktrees: Option<usize>,
}

/// What the open home shows.
struct State {
    tab: u64,
    /// The text box, once it is open.
    input: Option<u64>,
    /// Goes to the task that sends every update, in order.
    updates: mpsc::UnboundedSender<HomeUpdateParams>,
    keys: KeysConfig,
    /// The logo's name, as the animation left it.
    name: Vec<Span>,
    /// `None` until the daemon answered.
    agents: Option<Vec<String>>,
    /// Index of the chosen agent.
    agent: usize,
    mode: Mode,
    worktrees: Option<usize>,
    message: Option<Span>,
    /// An agent is starting: one at a time.
    starting: bool,
}

impl State {
    fn chosen(&self) -> Option<&String> {
        self.agents.as_ref()?.get(self.agent)
    }

    fn status(&self) -> Vec<Span> {
        let mut status = vec![self.mode.span()];
        if self.agents.is_some() {
            status.push(Span::new(SEPARATOR, Style::Muted));
            status.push(self.chosen().map_or_else(
                || Span::new(NO_AGENT, Style::Warn),
                |id| Span::new(id, Style::Muted),
            ));
        }
        status
    }

    fn menu(&self) -> Vec<HomeItem> {
        let item = |key: &str, desc: &str, kind| HomeItem {
            key: key.to_owned(),
            desc: desc.to_owned(),
            kind,
            action: String::new(),
            note: String::new(),
            note_style: Style::Muted,
        };
        let count = self.worktrees.map(|n| n.to_string());
        vec![
            item(&self.keys.new_agent, "New agent", HomeItemKind::Write),
            item(&self.keys.pending, "Pending", HomeItemKind::Pending),
            HomeItem {
                action: WORKTREES.to_owned(),
                note: count.unwrap_or_default(),
                ..item(&self.keys.worktrees, "Worktrees", HomeItemKind::Action)
            },
        ]
    }

    fn shown(&self) -> HomeUpdateParams {
        HomeUpdateParams {
            tab: self.tab,
            logo: logo(&self.name),
            status: self.status(),
            accent: self.mode.style(),
            message: self.message.clone(),
            menu: self.menu(),
        }
    }

    /// Takes the daemon's answer. An agent already chosen stays.
    fn learn(&mut self, facts: Result<Facts, String>) {
        match facts {
            Ok(facts) => {
                let wanted = self.chosen().cloned().or(facts.last);
                let at = wanted.and_then(|id| facts.agents.iter().position(|a| *a == id));
                self.agent = at.unwrap_or(0);
                self.agents = Some(facts.agents);
                self.worktrees = facts.worktrees;
                self.message.take_if(|m| m.style == Style::Warn);
            }
            Err(problem) => self.message = Some(Span::new(problem, Style::Warn)),
        }
    }
}

/// The plugin's home: one at a time, or none.
#[derive(Clone, Default)]
pub struct Home {
    state: Arc<Mutex<Option<State>>>,
}

impl Home {
    fn lock(&self) -> MutexGuard<'_, Option<State>> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the home in `tab` and shows it. `false` once it is closed.
    fn change(&self, tab: u64, change: impl FnOnce(&mut State)) -> bool {
        let mut open = self.lock();
        let Some(state) = open.as_mut().filter(|s| s.tab == tab) else {
            return false;
        };
        change(state);
        let _ = state.updates.send(state.shown());
        true
    }

    /// Opens the home, or goes to the open one. `at_start` puts it in the
    /// place of the empty tab, in answer to `home/show`.
    pub async fn open(
        &self,
        host: &Host,
        place: Place,
        config: &HarnessConfig,
        at_start: bool,
    ) -> Result<(), HostError> {
        let params = HomeOpenParams {
            root: place.root.clone().unwrap_or_else(|| place.data_dir.clone()),
            title: TITLE.to_owned(),
            home: true,
            at_start,
        };
        let TabOpenResult { tab } = host.request(methods::TAB_OPEN, &params).await?;
        if self.lock().as_ref().is_none_or(|s| s.tab != tab) {
            let frames = frames(&config.home);
            let opened = self.fill(host, tab, config, &frames).await;
            if opened.is_err() {
                self.lock().take_if(|s| s.tab == tab);
            }
            opened?;
            tokio::spawn(self.clone().animate(tab, frames));
        }
        let home = self.clone();
        tokio::spawn(async move {
            let facts = tokio::task::spawn_blocking(move || facts(&place)).await;
            let facts = facts.unwrap_or_else(|err| Err(err.to_string()));
            home.change(tab, |state| state.learn(facts));
        });
        Ok(())
    }

    /// Draws the first frame in the new tab `tab` and opens its text box,
    /// without waiting for the daemon.
    async fn fill(
        &self,
        host: &Host,
        tab: u64,
        config: &HarnessConfig,
        frames: &[Frame],
    ) -> Result<(), HostError> {
        let (updates, rx) = mpsc::unbounded_channel();
        let state = State {
            tab,
            input: None,
            updates,
            keys: config.keys.clone(),
            name: frames.first().map(|f| f.name.clone()).unwrap_or_default(),
            agents: None,
            agent: 0,
            mode: Mode::default(),
            worktrees: None,
            message: None,
            starting: false,
        };
        let first = state.shown();
        *self.lock() = Some(state);
        host.request::<_, Value>(home_methods::HOME_UPDATE, &first)
            .await
            .map_err(|err| match err.code {
                METHOD_NOT_FOUND => HostError {
                    message: OLD_RUVI.to_owned(),
                    ..err
                },
                _ => err,
            })?;
        let params = InputOpenParams {
            tab,
            prompt: String::new(),
            placeholder: PLACEHOLDER.to_owned(),
            keys: vec![
                Mode::key(&config.keys.switch_mode),
                ViewKey::new(&config.keys.switch_agent, SWITCH_AGENT, "agent"),
            ],
        };
        let InputOpenResult { input } = host.request(methods::UI_INPUT_OPEN, &params).await?;
        if let Some(state) = self.lock().as_mut().filter(|s| s.tab == tab) {
            state.input = Some(input);
        }
        tokio::spawn(send_updates(host.clone(), rx));
        Ok(())
    }

    /// Plays the logo's animation and stops: after the last frame nothing
    /// is sent.
    async fn animate(self, tab: u64, frames: Vec<Frame>) {
        for frame in frames {
            if !self.change(tab, |state| state.name = frame.name) {
                return;
            }
            tokio::time::sleep(frame.lasts).await;
        }
    }

    /// Takes a `ui/input/key`. Returns whether the box was the home's.
    pub fn key(&self, params: &Value) -> bool {
        let Ok(InputKeyParams { input, action }) = serde_json::from_value(params.clone()) else {
            return false;
        };
        let Some(tab) = self.tab_of(input) else {
            return false;
        };
        self.change(tab, |state| match action.as_str() {
            SWITCH_MODE => state.mode = state.mode.switched(),
            SWITCH_AGENT => {
                let count = state.agents.as_ref().map_or(0, Vec::len).max(1);
                state.agent = (state.agent + 1) % count;
            }
            _ => {}
        })
    }

    /// Whether a `home/action` asks for the worktrees.
    pub fn wants_worktrees(&self, params: Value) -> bool {
        let action: Result<HomeActionParams, _> = serde_json::from_value(params);
        action.is_ok_and(|a| {
            a.action == WORKTREES && self.lock().as_ref().is_some_and(|s| s.tab == a.tab)
        })
    }

    /// Takes a `ui/input/closed`: the home's tab is gone.
    pub fn closed(&self, params: &Value) {
        if let Ok(InputClosedParams { input }) = serde_json::from_value(params.clone()) {
            self.lock().take_if(|s| s.input == Some(input));
        }
    }

    fn tab_of(&self, input: u64) -> Option<u64> {
        let open = self.lock();
        open.as_ref()
            .filter(|s| s.input == Some(input))
            .map(|s| s.tab)
    }

    /// Takes a `ui/input/submit`: starts the chosen agent, with the text as
    /// the first message of its chat. Returns whether the box was the
    /// home's.
    pub fn submit(&self, host: &Host, chats: &Chats, place: &Place, params: &Value) -> bool {
        let Ok(InputSubmitParams { input, text, .. }) = serde_json::from_value(params.clone())
        else {
            return false;
        };
        let Some(tab) = self.tab_of(input) else {
            return false;
        };
        if text.trim().is_empty() {
            return true;
        }
        let launch = Launch {
            home: self.clone(),
            host: host.clone(),
            chats: chats.clone(),
            tab,
            input,
            text,
        };
        let mut ready = Err(None);
        self.change(tab, |state| {
            ready = match (&place.root, state.chosen()) {
                _ if state.starting => Err(None),
                (None, _) => Err(Some(NO_PROJECT_ERROR)),
                (_, None) => Err(Some(NO_AGENT_ERROR)),
                (Some(root), Some(agent)) => Ok((root.clone(), agent.clone())),
            };
            if let Ok((_, agent)) = &ready {
                state.message = Some(Span::new(format!("Starting {agent}…"), Style::Muted));
                state.starting = true;
            }
        });
        match ready {
            Ok((root, agent)) => {
                let start = Start {
                    mode: self.mode(),
                    mode_key: self.mode_key(),
                };
                let socket = place.socket.clone();
                tokio::spawn(launch.run(agent, root, socket, start));
            }
            // The one that starts already has a message.
            Err(None) => launch.give_back(),
            Err(Some(problem)) => launch.fail(problem.to_owned()),
        }
        true
    }

    fn mode(&self) -> Mode {
        self.lock().as_ref().map(|s| s.mode).unwrap_or_default()
    }

    fn mode_key(&self) -> String {
        let open = self.lock();
        let keys = open.as_ref().map(|s| s.keys.clone()).unwrap_or_default();
        keys.switch_mode
    }
}

/// One text on its way to a new agent.
struct Launch {
    home: Home,
    host: Host,
    chats: Chats,
    tab: u64,
    input: u64,
    text: String,
}

impl Launch {
    async fn run(self, agent: String, root: PathBuf, socket: PathBuf, start: Start) {
        let (ask, daemon) = (
            json!({ "repoPath": root, "backend": agent }),
            socket.clone(),
        );
        let started = tokio::task::spawn_blocking(move || {
            DaemonClient::new(daemon)
                .call("agent/start", &ask)
                .map_err(|err| err.to_string())
        })
        .await
        .unwrap_or_else(|err| Err(err.to_string()));
        let info = match started {
            Ok(mut answer) => answer["agent"].take(),
            Err(problem) => return self.fail(format!("{agent} did not start: {problem}")),
        };
        let id = info["id"].as_str().unwrap_or_default().to_owned();
        let worktree = PathBuf::from(info["worktree"].as_str().unwrap_or_default());
        let target = Target {
            id: id.clone(),
            project_root: root,
            socket,
        };
        match chat::open(&self.host, &self.chats, target, worktree, start).await {
            Ok(chat) => {
                self.chats.send(&self.host, chat, &self.text, &[]);
                let close = json!({ "tab": self.tab });
                let _ = self
                    .host
                    .request::<_, Value>(home_methods::HOME_CLOSE, &close)
                    .await;
            }
            Err(err) => self.fail(format!(
                "{id} started, but its chat did not open: {}. Try :Harness chat {id}",
                err.message
            )),
        }
    }

    /// Says why the text wasn't used, and puts it back in the box. With the
    /// home closed meanwhile, the reason is a message.
    fn fail(self, problem: String) {
        let shown = self.home.change(self.tab, |state| {
            state.message = Some(Span::new(&*problem, Style::Error));
            state.starting = false;
        });
        if shown {
            return self.give_back();
        }
        let host = self.host;
        tokio::spawn(async move {
            crate::plugin::show(&host, true, Level::Error, problem).await;
        });
    }

    fn give_back(self) {
        let params = InputRestoreParams {
            input: self.input,
            text: self.text,
        };
        let host = self.host;
        tokio::spawn(async move {
            let _ = host
                .request::<_, Value>(home_methods::UI_INPUT_RESTORE, &params)
                .await;
        });
    }
}

/// Sends the home's updates one after the other, so none overtakes another.
async fn send_updates(host: Host, mut updates: mpsc::UnboundedReceiver<HomeUpdateParams>) {
    while let Some(update) = updates.recv().await {
        // Refused once the tab is gone: nothing is left to show it on.
        let _ = host
            .request::<_, Value>(home_methods::HOME_UPDATE, &update)
            .await;
    }
}

/// Asks the daemon what the home shows. Blocks.
fn facts(place: &Place) -> Result<Facts, String> {
    let client = DaemonClient::new(&place.socket);
    let backends = client
        .call("backend/list", &Value::Null)
        .map_err(|err| err.to_string())?;
    let agents = backends["backends"].as_array().into_iter().flatten();
    let worktrees = place.root.as_ref().and_then(|root| {
        let list = client.call("worktree/list", &json!({ "repoPath": root }));
        Some(list.ok()?["worktrees"].as_array()?.len())
    });
    Ok(Facts {
        agents: agents
            .filter(|a| a["kind"] != ACP)
            .filter_map(|a| Some(a["id"].as_str()?.to_owned()))
            .collect(),
        last: backends["last"].as_str().map(str::to_owned),
        worktrees,
    })
}

#[cfg(test)]
#[path = "home_tests.rs"]
mod tests;
