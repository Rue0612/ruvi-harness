//! The window of AI models (harness decision `0042`): opened from the home,
//! it lists the roles; opened from a chat, it has them on top. The daemon
//! keeps the choices.

use crate::daemon::Daemon;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::daemon::DaemonClient;
use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use ruvi_plugin_sdk::protocol::{
    Level, UiKeyParams, UiResizedParams, UiUpdateParams, View, ViewId, ViewKind, ViewRef, methods,
};

use crate::agents_map::OnModel;
use crate::mode::{choices, view_key};
use crate::models_rows::{CHAT_ROLES, Choice, Choices, Role, Row, Screen, Top, models, roles};
use crate::singleton_float::{self, FloatState};

/// What the window sends for the key that takes a line.
const CHOOSE: &str = "choose";
/// The key that does.
const CHOOSE_KEY: &str = "<CR>";
/// What it sends to go back, or to drop a role's choice.
const BACK: &str = "back";
/// What it sends to go to the next role of a chat's window.
const NEXT: &str = "next";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 70;
const HEIGHT: u8 = 70;
const TITLE: &str = "AI models";

/// The agent a window was opened for, from its chat or from its card.
#[derive(Clone, Debug)]
pub struct For {
    pub who: Who,
    /// What it runs, when the daemon said.
    pub now: Option<Choice>,
}

/// Whose model the window changes, besides those of the roles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    /// The agent of the chat with this input box.
    Chat(u64),
    /// An agent of the map.
    Card(OnModel),
}

/// What a key asks the plugin to do, once the window has taken it.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// Keep a choice for a role.
    Set(Role, Option<Choice>),
    /// Change the agent or model of one agent.
    Change { who: Who, to: Choice },
}

struct Open {
    view: u64,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    keys: KeysConfig,
    choices: Choices,
    one: Option<For>,
    /// The role whose models are listed; `None` for the list of roles.
    at: Option<Role>,
    /// Whether a background `ask: true` probe is still running.
    probing: bool,
    rows: Vec<Row>,
}

impl Open {
    fn now(&self, role: Role) -> Option<&Choice> {
        match (&self.one, role) {
            (Some(one), Role::ThisChat) => one.now.as_ref(),
            _ => self.choices.own(role),
        }
    }

    fn initial_cursor(&self) -> Option<usize> {
        let active = self.at.and_then(|role| {
            let target = Row::Pick(self.now(role).cloned());
            self.rows.iter().position(|row| *row == target)
        });
        active.or_else(|| self.rows.iter().position(|row| *row != Row::Text))
    }

    fn screen(&self) -> Screen {
        let Some(role) = self.at else {
            return roles(&self.choices, self.cols, self.probing);
        };
        let now = self.now(role);
        let top = match &self.one {
            None => Top::Role,
            Some(For {
                who: Who::Chat(_), ..
            }) => Top::Tabs,
            Some(For {
                who: Who::Card(card),
                ..
            }) => Top::Agent {
                id: &card.id,
                in_team: card.in_team,
            },
        };
        models(&self.choices, role, now, &top, self.probing)
    }

    /// The window as it is now, keeping what each line does.
    fn list(&mut self) -> View {
        let Screen { lines, rows } = self.screen();
        let selectable = choices(&rows, |row| *row == Row::Text);
        self.rows = rows;
        let keys = &self.keys;
        let mut view_keys = vec![view_key(CHOOSE_KEY, CHOOSE, "choose")];
        match self.one.as_ref().map(|one| &one.who) {
            Some(Who::Chat(_)) => {
                view_keys.push(view_key(&keys.next_role, NEXT, "next role"));
            }
            // One agent: nowhere to go.
            Some(Who::Card(_)) => {}
            None => {
                let what = if self.at.is_some() {
                    "back"
                } else {
                    "use default"
                };
                view_keys.push(view_key(&keys.back, BACK, what));
            }
        }
        View {
            kind: ViewKind::Float,
            title: Some(TITLE.to_owned()),
            lines,
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            cursor: self.initial_cursor(),
            selectable: Some(selectable),
            keys: view_keys,
            ..View::default()
        }
    }
}

impl FloatState for Open {
    fn view_id(&self) -> ViewId {
        ViewId(self.view)
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id.0;
    }

    fn cols(&self) -> Option<u16> {
        self.cols
    }

    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }

    fn render(&mut self) -> View {
        self.list()
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct ModelsView {
    open: Arc<Mutex<Option<Open>>>,
}

/// Calls `method` with `params`, off the message loop.
pub(crate) async fn ask(
    socket: &Daemon,
    method: &'static str,
    params: Value,
) -> Result<Value, String> {
    let client = DaemonClient::new(socket);
    let called = tokio::task::spawn_blocking(move || {
        client.call(method, &params).map_err(|err| err.to_string())
    });
    called.await.unwrap_or_else(|err| Err(err.to_string()))
}

fn parse(answer: Value) -> Result<Choices, String> {
    serde_json::from_value(answer).map_err(|err| err.to_string())
}

/// The lines that can be chosen, and what each does.
fn can_choose(rows: &[Row]) -> impl Iterator<Item = (usize, &Row)> {
    let rows = rows.iter().enumerate();
    rows.filter(|(_, row)| **row != Row::Text)
}

fn needs_probe(choices: &Choices) -> bool {
    choices.agents.iter().any(|agent| agent.models.is_empty())
}

impl ModelsView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window: on the roles, or on `one` agent's own models.
    pub async fn show(&self, host: &Host, socket: Daemon, keys: KeysConfig, one: Option<For>) {
        let at = one.as_ref().map(|_| Role::ThisChat);
        self.show_at(host, socket, keys, (one, at)).await;
    }

    /// Opens the window on the models of `role`.
    pub async fn show_role(&self, host: &Host, socket: Daemon, keys: KeysConfig, role: Role) {
        self.show_at(host, socket, keys, (None, Some(role))).await;
    }

    async fn show_at(
        &self,
        host: &Host,
        socket: Daemon,
        keys: KeysConfig,
        (one, at): (Option<For>, Option<Role>),
    ) {
        let choices = ask(&socket, "model/list", json!({ "ask": false })).await;
        let choices = match choices.and_then(parse) {
            Ok(choices) => choices,
            Err(problem) => return tell(host, Level::Warn, problem).await,
        };
        let probing = needs_probe(&choices);
        let open = Open {
            view: 0,
            cols: None,
            at,
            keys,
            choices,
            one,
            probing,
            rows: Vec::new(),
        };
        if let Some((view, cols)) = singleton_float::show(&self.open, host, open).await {
            self.lay_out(host, view.0, cols);
        }
        if probing && let Some(view) = self.lock().as_ref().map(|o| o.view) {
            let (this, host) = (self.clone(), host.clone());
            tokio::spawn(async move { this.refresh(&host, &socket, view).await });
        }
    }

    /// Probes uncached drivers in the background and refreshes `view` if it is
    /// still open.
    async fn refresh(&self, host: &Host, socket: &Daemon, view: u64) {
        let probed = ask(socket, "model/list", json!({ "ask": true })).await;
        let (choices, problem) = match probed.and_then(parse) {
            Ok(choices) => (Some(choices), None),
            Err(problem) => (None, Some(problem)),
        };
        let update = {
            let mut open = self.lock();
            let Some(shown) = open.as_mut().filter(|o| o.view == view) else {
                return;
            };
            shown.probing = false;
            if let Some(choices) = choices {
                shown.choices = choices;
            }
            let before = std::mem::take(&mut shown.rows);
            let mut content = shown.list();
            // The user may have moved while the agents were asked. Only when
            // another choice is on that line now does the cursor go to the
            // one in use.
            if can_choose(&before).eq(can_choose(&shown.rows)) {
                content.cursor = None;
            }
            UiUpdateParams {
                view: ViewId(view),
                content,
            }
        };
        let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        if let Some(problem) = problem {
            tell(host, Level::Warn, problem).await;
        }
    }

    /// Takes a `ui/key` of this window. `None` when it isn't its own, or
    /// when the window only moves.
    pub fn key(&self, host: &Host, params: &Value) -> Option<Asked> {
        let UiKeyParams {
            view: ViewId(view),
            action,
            line,
        } = serde_json::from_value(params.clone()).ok()?;
        let mut open = self.lock();
        let shown = open.as_mut().filter(|o| o.view == view)?;
        let row = line.and_then(|line| shown.rows.get(line)).cloned();
        match (action.as_str(), row) {
            (CHOOSE, Some(Row::Role(role))) => shown.at = Some(role),
            (CHOOSE, Some(Row::Pick(choice))) => {
                let role = shown.at?;
                let Some(one) = shown.one.as_ref() else {
                    return Some(Asked::Set(role, choice));
                };
                let asked = match (role, choice) {
                    (Role::ThisChat, Some(to)) => Asked::Change {
                        who: one.who.clone(),
                        to,
                    },
                    (role, choice) => Asked::Set(role, choice),
                };
                *open = None;
                let host = host.clone();
                tokio::spawn(async move { close(&host, view).await });
                return Some(asked);
            }
            (BACK, row) if shown.one.is_none() => match (shown.at, row) {
                (Some(_), _) => shown.at = None,
                (None, Some(Row::Role(role))) => return Some(Asked::Set(role, None)),
                _ => return None,
            },
            (NEXT, _) => {
                let at = CHAT_ROLES.iter().position(|r| Some(*r) == shown.at)?;
                shown.at = Some(CHAT_ROLES[(at + 1) % CHAT_ROLES.len()]);
            }
            _ => return None,
        }
        let update = UiUpdateParams {
            view: ViewId(view),
            content: shown.list(),
        };
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        });
        None
    }

    /// Has the daemon keep `choice` for `role`. The home's window goes back
    /// to the roles; a chat's is closed, so a message says it was kept.
    pub async fn set(&self, host: &Host, socket: &Daemon, role: Role, choice: Option<Choice>) {
        let name = choice
            .as_ref()
            .map_or_else(|| "the default".to_owned(), Choice::name);
        let params = json!({ "for": role, "choice": choice });
        let kept = ask(socket, "model/set", params).await.and_then(parse);
        let choices = match kept {
            Ok(choices) => choices,
            Err(problem) => return tell(host, Level::Warn, problem).await,
        };
        let update = self.lock().as_mut().map(|open| {
            open.choices = choices;
            open.at = None;
            UiUpdateParams {
                view: ViewId(open.view),
                content: open.list(),
            }
        });
        match update {
            Some(update) => {
                let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
            }
            None => tell(host, Level::Info, format!("{}: {name}", role.name())).await,
        }
    }

    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        if let Ok(params) = serde_json::from_value::<UiResizedParams>(params.clone()) {
            self.lay_out(host, params.view.0, params.cols);
        }
    }

    /// Draws the window again for `cols` columns, when `view` is its own and
    /// that changes a line.
    fn lay_out(&self, host: &Host, view: u64, cols: u16) {
        let update = {
            let mut open = self.lock();
            let Some(shown) = open.as_mut().filter(|o| o.view == view) else {
                return;
            };
            let before = shown.screen().lines;
            shown.cols = Some(cols);
            if shown.screen().lines == before {
                return;
            }
            let content = View {
                // It stays where the user moved it.
                cursor: None,
                ..shown.list()
            };
            UiUpdateParams {
                view: ViewId(view),
                content,
            }
        };
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        });
    }

    /// Takes a `ui/closed`.
    pub fn closed(&self, params: &Value) {
        if let Ok(ViewRef { view: ViewId(view) }) = serde_json::from_value(params.clone()) {
            self.lock().take_if(|o| o.view == view);
        }
    }
}

async fn close(host: &Host, view: u64) {
    let _ = host
        .request::<_, Value>(methods::UI_CLOSE, &ViewRef { view: ViewId(view) })
        .await;
}

async fn tell(host: &Host, level: Level, message: String) {
    crate::plugin::show(host, true, level, message).await;
}

#[cfg(test)]
#[path = "models_view_tests.rs"]
mod tests;
