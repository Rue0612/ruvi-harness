//! The home tab: write what you want, and a new agent starts on it in its
//! own chat (harness decision `0022`, Ruvi decision 0041).
//!
//! Ruvi draws it. The plugin sends all it shows on every change, in order,
//! and what it shows is real: the agents in the config, the mode, and how
//! many worktrees the project has. Ruvi itself counts what waits for you.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::config::{HarnessConfig, KeysConfig};
use ruvi_plugin_sdk::protocol::{
    HomeActionParams, HomeContent, HomeItem, HomeItemKind, HomeUpdateParams, InputRef,
    METHOD_NOT_FOUND, Span, Style, TabOpenParams, TabOpenResult, TabRef, UiInputKeyParams,
    UiInputOpenParams, UiInputOpenResult, UiInputRefParams, UiInputSubmitParams, methods,
};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::chat::{Chats, Start};
pub use crate::home_facts::Place;
use crate::home_facts::{Facts, facts};
use crate::home_launch::Launch;
use crate::home_logo::{Frame, frames, logo};
use crate::home_sign_ins::line;
use crate::mode::{Mode, SWITCH_MODE, span, view_key};
use crate::models_rows::Choice;
use crate::sign_in_view::SignInView;

/// The tab's title.
const TITLE: &str = "Harness";
/// Shown, dimmed, while the box is empty.
const PLACEHOLDER: &str = "What should the agent do?";
/// What the box sends for the key that goes to the next agent.
const SWITCH_AGENT: &str = "agent";
/// What the menu sends for its worktrees line.
pub const WORKTREES: &str = "worktrees";
/// What the menu sends for its map line.
pub const MAP: &str = "map";
/// What the menu sends for its line of AI models.
pub const MODELS: &str = "models";
/// What the menu sends for the spending limits.
pub const LIMITS: &str = "limits";
/// What the menu and the box send for the saved chats.
pub const CHATS: &str = "chats";
/// Between the mode and the agent.
const SEPARATOR: &str = " · ";
/// In the place of the agent when the config has none that can start.
const NO_AGENT: &str = "no agent in config.toml";
/// In a message, before the daemon said which agents there are.
const ANY_AGENT: &str = "the agent";
/// Why nothing starts without an agent.
pub(crate) const NO_AGENT_ERROR: &str =
    "No agent to start: add one to [plugin.ruvi-harness.config.agents] in config.toml.";
/// Why nothing starts outside a project.
const NO_PROJECT_ERROR: &str = "No project is open: start Ruvi inside a Git repository.";
/// Why the home doesn't open in a Ruvi without it.
const OLD_RUVI: &str = "this Ruvi has no home tab (Ruvi decision 0041); update it";

/// What the open home shows.
pub(crate) struct State {
    tab: u64,
    /// The text box, once it is open.
    input: Option<u64>,
    /// Goes to the task that sends every update, in order.
    updates: mpsc::UnboundedSender<HomeUpdateParams>,
    keys: KeysConfig,
    /// The logo, as the animation left it.
    pub(crate) frame: Frame,
    /// `None` until the daemon answered.
    agents: Option<Vec<String>>,
    /// Index of the chosen agent.
    agent: usize,
    mode: Mode,
    worktrees: Option<usize>,
    chats: Option<usize>,
    running: Option<usize>,
    default_ai: Option<Choice>,
    /// What all agents spent, of their limit.
    spent: Option<String>,
    chats_ai: Option<Choice>,
    /// Who the agents are signed in as, when the harness keeps a login.
    pub(crate) sign_ins: Option<Span>,
    message: Option<Span>,
    /// An agent is starting: one at a time.
    starting: bool,
}

impl State {
    fn chosen(&self) -> Option<&String> {
        self.agents.as_ref()?.get(self.agent)
    }

    /// Says why no agent started; another may now.
    pub(crate) fn did_not_start(&mut self, problem: &str) {
        self.message = Some(span(problem, Style::Error));
        self.starting = false;
    }

    /// `id`, with the model it starts with when one was chosen for it.
    fn ai_of(&self, id: &str) -> String {
        let chosen = self.chats_ai.as_ref().filter(|ai| ai.agent == id);
        chosen.map_or_else(|| id.to_owned(), Choice::name)
    }

    fn status(&self) -> Vec<Span> {
        let mut status = vec![self.mode.span()];
        if self.agents.is_some() {
            status.push(span(SEPARATOR, Style::Muted));
            status.push(self.chosen().map_or_else(
                || span(NO_AGENT, Style::Warn),
                |id| span(self.ai_of(id), Style::Muted),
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
        let open = self.running.map(|n| format!("{n} open"));
        let count = |n: Option<usize>| n.map(|n| n.to_string()).unwrap_or_default();
        let mut menu = vec![
            item(&self.keys.new_agent, "New agent", HomeItemKind::Write),
            HomeItem {
                action: MAP.to_owned(),
                note: open.unwrap_or_default(),
                note_style: Style::Info,
                ..item(&self.keys.map, "Map of the agents", HomeItemKind::Action)
            },
            item(&self.keys.pending, "Pending", HomeItemKind::Pending),
            HomeItem {
                action: WORKTREES.to_owned(),
                note: count(self.worktrees),
                ..item(&self.keys.worktrees, "Worktrees", HomeItemKind::Action)
            },
            HomeItem {
                action: CHATS.to_owned(),
                note: count(self.chats),
                ..item(&self.keys.chats, "Chats", HomeItemKind::Action)
            },
            HomeItem {
                action: MODELS.to_owned(),
                note: self
                    .default_ai
                    .as_ref()
                    .map(Choice::name)
                    .unwrap_or_default(),
                ..item(&self.keys.models, "AI models", HomeItemKind::Action)
            },
            HomeItem {
                action: LIMITS.to_owned(),
                note: self.spent.clone().unwrap_or_default(),
                ..item(&self.keys.limits, "Spending limits", HomeItemKind::Action)
            },
        ];
        let who = self.sign_ins.as_ref();
        menu.extend(who.map(|who| line(&self.keys.sign_ins, who)));
        menu
    }

    fn shown(&self) -> HomeUpdateParams {
        HomeUpdateParams {
            tab: TabRef(self.tab),
            content: HomeContent {
                logo: logo(&self.frame),
                status: self.status(),
                accent: self.mode.style(),
                message: self.message.clone(),
                menu: self.menu(),
            },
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
                self.chats = facts.chats;
                self.running = facts.running;
                self.default_ai = facts.default_ai;
                self.spent = facts.spent;
                self.chats_ai = facts.chats_ai;
                self.message.take_if(|m| m.style == Style::Warn);
            }
            Err(problem) => self.message = Some(span(problem, Style::Warn)),
        }
    }
}

/// The plugin's home: one at a time, or none.
#[derive(Clone, Default)]
pub struct Home {
    state: Arc<Mutex<Option<State>>>,
    /// The window of sign-ins, which also opens when an agent needs one.
    pub(crate) sign_ins: SignInView,
}

impl Home {
    fn lock(&self) -> MutexGuard<'_, Option<State>> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the home in `tab` and shows it. `false` once it is closed.
    pub(crate) fn change(&self, tab: u64, change: impl FnOnce(&mut State)) -> bool {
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
        let params = TabOpenParams {
            root: place
                .root
                .clone()
                .unwrap_or_else(|| place.data_dir.clone())
                .to_string_lossy()
                .into_owned(),
            title: Some(TITLE.to_owned()),
            focus: true,
            transcript: false,
            chat: false,
            home: true,
            at_start,
        };
        let TabOpenResult {
            tab: TabRef(tab), ..
        } = host.request(methods::TAB_OPEN, &params).await?;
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
            let socket = place.socket.clone();
            let _ = home.ask(tab, place).await;
            // Last, because the provider's program takes a moment to answer.
            home.ask_sign_ins(&socket).await;
        });
        Ok(())
    }

    /// Asks the daemon what the home in `tab` shows. Returns the chosen
    /// agent, or why there was no answer.
    pub(crate) async fn ask(&self, tab: u64, place: Place) -> Result<Option<String>, String> {
        let facts = tokio::task::spawn_blocking(move || facts(&place)).await;
        let facts = facts.unwrap_or_else(|err| Err(err.to_string()));
        let problem = facts.as_ref().err().cloned();
        let mut chosen = None;
        self.change(tab, |state| {
            state.learn(facts);
            chosen = state.chosen().cloned();
        });
        problem.map_or(Ok(chosen), Err)
    }

    pub(crate) fn tab(&self) -> Option<u64> {
        self.lock().as_ref().map(|s| s.tab)
    }

    /// Shows the open home what a new choice of AI changed: its agent is
    /// the one chosen for chats now.
    pub(crate) async fn choice_changed(&self, place: Place) {
        let Some(tab) = self.tab() else {
            return;
        };
        // No agent has this index, so the daemon's answer picks one.
        self.change(tab, |state| state.agent = usize::MAX);
        // A problem is shown in the home.
        let _ = self.ask(tab, place).await;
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
            frame: frames.first().cloned().unwrap_or_default(),
            agents: None,
            agent: 0,
            mode: Mode::default(),
            worktrees: None,
            chats: None,
            running: None,
            default_ai: None,
            spent: None,
            chats_ai: None,
            sign_ins: None,
            message: None,
            starting: false,
        };
        let first = state.shown();
        *self.lock() = Some(state);
        host.request::<_, Value>(methods::HOME_UPDATE, &first)
            .await
            .map_err(|err| match err.code {
                METHOD_NOT_FOUND => HostError {
                    message: OLD_RUVI.to_owned(),
                    ..err
                },
                _ => err,
            })?;
        let params = UiInputOpenParams {
            images: false,
            tab: TabRef(tab),
            prompt: Some(String::new()),
            placeholder: Some(PLACEHOLDER.to_owned()),
            keys: vec![
                Mode::key(&config.keys.switch_mode),
                view_key(&config.keys.switch_agent, SWITCH_AGENT, "agent"),
                view_key(&config.keys.open_chats, CHATS, "chats"),
            ],
        };
        let UiInputOpenResult {
            input: InputRef(input),
        } = host.request(methods::UI_INPUT_OPEN, &params).await?;
        if let Some(state) = self.lock().as_mut().filter(|s| s.tab == tab) {
            state.input = Some(input);
        }
        tokio::spawn(send_updates(host.clone(), rx));
        Ok(())
    }

    /// Takes a `ui/input/key`. Returns whether the box was the home's.
    pub fn key(&self, params: &Value) -> bool {
        let Some((tab, action)) = self.key_of(params) else {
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

    /// Whether a `ui/input/key` of the home asks for the saved chats.
    pub fn asks_chats(&self, params: &Value) -> bool {
        self.key_of(params)
            .is_some_and(|(_, action)| action == CHATS)
    }

    /// The home's tab and what the key in its box does.
    fn key_of(&self, params: &Value) -> Option<(u64, String)> {
        let UiInputKeyParams {
            input: InputRef(input),
            action,
        } = serde_json::from_value(params.clone()).ok()?;
        Some((self.tab_of(input)?, action))
    }

    /// The menu line a `home/action` of the open home asks for.
    pub fn action(&self, params: Value) -> Option<String> {
        let HomeActionParams {
            tab: TabRef(tab),
            action,
        } = serde_json::from_value(params).ok()?;
        let open = self.lock();
        open.as_ref().filter(|s| s.tab == tab).map(|_| action)
    }

    /// Takes a `ui/input/closed`: the home's tab is gone.
    pub fn closed(&self, params: &Value) {
        if let Ok(UiInputRefParams {
            input: InputRef(input),
        }) = serde_json::from_value(params.clone())
        {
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
        let Ok(UiInputSubmitParams {
            input: InputRef(input),
            text,
            ..
        }) = serde_json::from_value(params.clone())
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
                (_, None) if state.agents.is_some() => Err(Some(NO_AGENT_ERROR)),
                (Some(root), agent) => Ok((root.clone(), agent.cloned())),
            };
            if let Ok((_, agent)) = &ready {
                let agent = agent.as_deref().unwrap_or(ANY_AGENT);
                state.message = Some(span(format!("Starting {agent}…"), Style::Muted));
                state.starting = true;
            }
        });
        match ready {
            Ok((root, agent)) => {
                let start = Start {
                    mode: self.mode(),
                    mode_key: self.keys().switch_mode,
                    ai_key: self.keys().change_model,
                    limit_key: self.keys().change_limit,
                    ..Start::default()
                };
                tokio::spawn(launch.run(agent, root, place.clone(), start));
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

    fn keys(&self) -> KeysConfig {
        let open = self.lock();
        open.as_ref().map(|s| s.keys.clone()).unwrap_or_default()
    }
}

/// Sends the home's updates one after the other, so none overtakes another.
async fn send_updates(host: Host, mut updates: mpsc::UnboundedReceiver<HomeUpdateParams>) {
    while let Some(update) = updates.recv().await {
        // Refused once the tab is gone: nothing is left to show it on.
        let _ = host
            .request::<_, Value>(methods::HOME_UPDATE, &update)
            .await;
    }
}

#[cfg(test)]
#[path = "home_tests.rs"]
mod tests;
