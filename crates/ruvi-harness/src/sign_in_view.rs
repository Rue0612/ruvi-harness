//! The window of sign-ins (harness ADR `0058`): who the agents are signed in
//! as, and signing them in and out. The daemon runs the provider's program,
//! and Ruvi opens the browser after asking.

use crate::daemon::Daemon;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use ruvi_harnessd::client::ClientError;

use crate::daemon::DaemonClient;
use ruvi_harnessd::supervisor::CANCELLED;
use ruvi_harnessd::supervisor_sign_in::SIGN_IN_OPEN;
use ruvi_plugin_sdk::protocol::{
    FieldMask, Level, METHOD_NOT_FOUND, UiKeyParams, UiOpenResult, UiUpdateParams, View, ViewField,
    ViewId, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::mode::{choices, view_key};
use crate::models_view::ask;
use crate::sign_in_rows::{Browser, Page, Row, Screen, SignIn, screen};
use crate::singleton_float::{self, FloatState};

#[path = "sign_in_browse.rs"]
mod browse;
#[path = "sign_in_code.rs"]
mod code;

/// What the window sends for the key that takes a line.
const CHOOSE: &str = "choose";
/// The key that does.
const CHOOSE_KEY: &str = "<CR>";
/// What the window sends to return to the list of agents.
const BACK: &str = "back";
/// The key that does.
const BACK_KEY: &str = "<BS>";
/// What the field of a pasted code is called.
const CODE_LABEL: &str = "Code";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 72;
const HEIGHT: u8 = 60;
/// Its height when it shows an address.
const ADDRESS_HEIGHT: u8 = 90;

struct Open {
    view: u64,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    socket: Daemon,
    agents: Vec<SignIn>,
    page: Page,
    problem: Option<String>,
    /// The page of the provider, while the user signs in.
    address: Option<String>,
    rows: Vec<Row>,
}

impl Open {
    fn screen(&self) -> Screen {
        let problem = self.problem.as_deref();
        let address = self.address.as_deref();
        screen(&self.agents, &self.page, problem, self.cols, address)
    }

    fn view(&mut self) -> View {
        let Screen {
            title,
            lines,
            rows,
            field,
            copy,
            ..
        } = self.screen();
        let selectable = choices(&rows, |row| *row == Row::Text);
        self.rows = rows;
        let mut keys = vec![view_key(CHOOSE_KEY, CHOOSE, "choose")];
        if matches!(self.page, Page::Agent(_)) && self.agents.len() > 1 {
            keys.push(view_key(BACK_KEY, BACK, "back"));
        }
        View {
            kind: ViewKind::Float,
            title: Some(title),
            lines,
            width: Some(WIDTH),
            height: Some(if copy.is_some() {
                ADDRESS_HEIGHT
            } else {
                HEIGHT
            }),
            list: true,
            field: field.map(|at| ViewField {
                label: CODE_LABEL.to_owned(),
                mask: Some(FieldMask::AllButStart),
                at: Some(at),
            }),
            copy,
            cursor: selectable.first().copied(),
            selectable: Some(selectable),
            keys,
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
        self.view()
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct SignInView {
    open: Arc<Mutex<Option<Open>>>,
    /// How many times each agent was signed in here.
    signed_in: Arc<watch::Sender<HashMap<String, u64>>>,
    /// Whether the floating window is currently open.
    shown: Arc<watch::Sender<bool>>,
}

/// Who is signed in, for each agent with a login that the harness keeps.
pub(crate) async fn list(socket: &Daemon) -> Result<Vec<SignIn>, String> {
    let mut answer = ask(socket, "sign_in/list", json!({})).await?;
    serde_json::from_value(answer["signIns"].take()).map_err(|err| err.to_string())
}

impl SignInView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        singleton_float::lock(&self.open)
    }

    /// Opens the window: on `agent`, on the only one there is, or on them all.
    /// Reuses an existing open float via `UI_UPDATE`, falling back to closing
    /// the stale float and opening a new one if `UI_UPDATE` fails.
    pub async fn show(&self, host: &Host, socket: Daemon, agent: Option<&str>) {
        let agents = match list(&socket).await {
            Ok(agents) => agents,
            Err(problem) => return crate::plugin::show(host, true, Level::Warn, problem).await,
        };
        let wanted = agents
            .iter()
            .position(|one| Some(one.agent.as_str()) == agent);
        let only = (agents.len() == 1).then_some(0);
        let mut open = Open {
            view: 0,
            cols: None,
            socket,
            agents,
            page: wanted.or(only).map_or(Page::Agents, Page::Agent),
            problem: None,
            address: None,
            rows: Vec::new(),
        };
        let existing = {
            let mut guard = self.lock();
            if let Some(prev) = guard.take() {
                open.view = prev.view;
                open.cols = prev.cols;
                let content = open.view();
                *guard = Some(open);
                Ok((prev, content))
            } else {
                Err(open)
            }
        };
        let mut open = match existing {
            Ok((prev, content)) => {
                cancel(&prev).await;
                let update = UiUpdateParams {
                    view: ViewId(prev.view),
                    content: content.clone(),
                };
                if host
                    .request::<_, Value>(methods::UI_UPDATE, &update)
                    .await
                    .is_ok()
                {
                    return;
                }
                let reopen = self.lock().take_if(|o| o.view == prev.view);
                singleton_float::close(host, ViewId(prev.view)).await;
                if let Some(mut reopen) = reopen {
                    reopen.cols = None;
                    let content = reopen.view();
                    self.open_new(host, reopen, content).await;
                }
                return;
            }
            Err(open) => open,
        };
        let content = open.view();
        self.open_new(host, open, content).await;
    }

    async fn open_new(&self, host: &Host, mut open: Open, content: View) {
        match host
            .request::<_, UiOpenResult>(methods::UI_OPEN, &content)
            .await
        {
            Ok(UiOpenResult {
                view: ViewId(view),
                cols,
                ..
            }) => {
                open.view = view;
                let displaced = {
                    let mut guard = self.lock();
                    self.shown.send_replace(true);
                    guard.replace(open)
                };
                if let Some(cols) = cols {
                    singleton_float::lay_out(&self.open, host, ViewId(view), cols);
                }
                if let Some(old) = displaced {
                    close_open(host, &old).await;
                }
            }
            Err(err) => {
                {
                    let guard = self.lock();
                    if guard.is_none() {
                        self.shown.send_replace(false);
                    }
                }
                crate::plugin::show(host, true, Level::Error, err.message).await;
            }
        }
    }

    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        singleton_float::resized(&self.open, host, params);
    }

    /// Follows how many times each agent was signed in, from any window.
    pub fn signed_in(&self) -> watch::Receiver<HashMap<String, u64>> {
        self.signed_in.subscribe()
    }

    /// Waits until no sign-in float is open.
    pub async fn wait_closed(&self) {
        let mut shown = self.shown.subscribe();
        let _ = shown.wait_for(|open| !*open).await;
    }

    /// Signs `agent` in at once, in a window that closes when it worked.
    /// Otherwise the window stays, and says why.
    pub async fn sign_in(&self, host: &Host, socket: Daemon, agent: &str) {
        self.show(host, socket, Some(agent)).await;
        let at = self.lock().as_ref().and_then(|open| match open.page {
            Page::Agent(at) if open.agents[at].missing.is_none() => Some(at),
            _ => None,
        });
        if let Some(at) = at
            && self.start(host, at, false).await
        {
            self.close(host).await;
        }
    }

    /// The line that a `ui/key` of this window takes, for [`Self::take`].
    /// `None` when it isn't its own.
    pub fn key(&self, params: &Value) -> Option<Row> {
        let UiKeyParams {
            view: ViewId(view),
            action,
            line,
            ..
        } = serde_json::from_value(params.clone()).ok()?;
        let open = self.lock();
        let open = open.as_ref().filter(|o| o.view == view)?;
        if action == BACK && matches!(open.page, Page::Agent(_)) && open.agents.len() > 1 {
            return Some(Row::Back);
        }
        let row = line.and_then(|line| open.rows.get(line)).copied();
        Some(row.filter(|_| action == CHOOSE).unwrap_or(Row::Text))
    }

    /// Does what `row` says. Returns whether who is signed in may have
    /// changed.
    pub async fn take(&self, host: &Host, row: Row) -> bool {
        match row {
            // Ruvi copies by itself.
            Row::Text | Row::Copy => {}
            Row::Show(at) => {
                self.change(host, |open| {
                    open.page = Page::Agent(at);
                    open.problem = None;
                })
                .await;
            }
            Row::Start(at) => {
                self.start(host, at, false).await;
                return true;
            }
            Row::PasteCode(at) => {
                // Starting again ends the sign-in that waits for the browser.
                self.start(host, at, true).await;
                return true;
            }
            Row::OpenAgain => self.browse(host).await,
            Row::Back => {
                self.change(host, |open| {
                    if open.agents.len() > 1 {
                        open.page = Page::Agents;
                        open.problem = None;
                    }
                })
                .await;
            }
            Row::Close => self.close(host).await,
            Row::SignOut(at) => {
                self.sign_out(host, at).await;
                return true;
            }
        }
        false
    }

    async fn change(&self, host: &Host, change: impl FnOnce(&mut Open)) {
        let update = self.lock().as_mut().map(|open| {
            change(open);
            UiUpdateParams {
                view: ViewId(open.view),
                content: open.view(),
            }
        });
        if let Some(update) = update {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        }
    }

    /// The daemon and the agent at `at` of the open window.
    fn place(&self, at: usize) -> Option<(Daemon, String)> {
        let open = self.lock();
        let open = open.as_ref()?;
        Some((open.socket.clone(), open.agents.get(at)?.agent.clone()))
    }

    /// Returns whether someone signed in. With `paste`, the user pastes the
    /// code that the page shows.
    async fn start(&self, host: &Host, at: usize, paste: bool) -> bool {
        let Some((socket, agent)) = self.place(at) else {
            return false;
        };
        let name = agent.clone();
        self.change(host, |open| {
            open.page = if paste {
                Page::Code(at, Browser::NoPage)
            } else {
                Page::Waiting(at, Browser::NoPage)
            };
            open.address = None;
            open.problem = None;
        })
        .await;
        let (pages, mut page) = mpsc::unbounded_channel();
        let asked = tokio::task::spawn_blocking(move || {
            let mut no_asks =
                |ask: &str, _: &Value| Err((METHOD_NOT_FOUND, format!("unknown ask `{ask}`")));
            DaemonClient::new(socket).call_streaming(
                "sign_in/start",
                &json!({ "agent": agent, "paste": paste }),
                &mut no_asks,
                &mut |note, params| {
                    let url = params["url"].as_str().filter(|_| note == SIGN_IN_OPEN);
                    let _ = url.map(|url| pages.send(url.to_owned()));
                },
            )
        });
        // Its own task: the user may finish while Ruvi still asks.
        let (this, ruvi) = (self.clone(), host.clone());
        let browsing = tokio::spawn(async move {
            while let Some(url) = page.recv().await {
                this.change(&ruvi, |open| open.address = Some(url)).await;
                this.browse(&ruvi).await;
            }
        });
        let answer = asked.await;
        browsing.abort();
        let answer = match answer {
            Ok(Err(ClientError::DaemonError { code, .. })) if code == CANCELLED => return false,
            Ok(answer) => answer.map_err(|err| err.to_string()),
            Err(err) => Err(err.to_string()),
        };
        let signed_in = answer.is_ok();
        self.ended(host, at, answer).await;
        if signed_in {
            self.signed_in
                .send_modify(|times| *times.entry(name).or_default() += 1);
        }
        signed_in
    }

    /// Shows the account at `at` after a step that the daemon answered so.
    async fn ended(&self, host: &Host, at: usize, answer: Result<Value, String>) {
        self.change(host, |open| {
            open.address = None;
            open.page = Page::Agent(at);
            open.problem = answer.as_ref().err().cloned();
            if let (Ok(mut answer), Some(one)) = (answer, open.agents.get_mut(at)) {
                one.account = serde_json::from_value(answer["account"].take()).ok();
                one.problem = None;
            }
        })
        .await;
    }

    async fn sign_out(&self, host: &Host, at: usize) {
        let Some((socket, agent)) = self.place(at) else {
            return;
        };
        self.change(host, |open| {
            open.page = Page::SigningOut(at);
            open.problem = None;
        })
        .await;
        let answer = ask(&socket, "sign_in/end", json!({ "agent": agent })).await;
        self.ended(host, at, answer).await;
    }

    async fn close(&self, host: &Host) {
        let open = {
            let mut guard = self.lock();
            let open = guard.take();
            if open.is_some() {
                self.shown.send_replace(false);
            }
            open
        };
        if let Some(open) = open {
            close_open(host, &open).await;
        }
    }

    /// Takes a `ui/closed`: a sign-in that waits is cancelled.
    pub fn closed(&self, params: &Value) {
        let Ok(ViewRef { view: ViewId(view) }) = serde_json::from_value(params.clone()) else {
            return;
        };
        let open = {
            let mut guard = self.lock();
            let open = guard.take_if(|open| open.view == view);
            if open.is_some() {
                self.shown.send_replace(false);
            }
            open
        };
        if let Some(open) = open {
            tokio::spawn(async move { cancel(&open).await });
        }
    }
}

async fn close_open(host: &Host, open: &Open) {
    singleton_float::close(host, ViewId(open.view)).await;
    cancel(open).await;
}

async fn cancel(open: &Open) {
    if let Page::Waiting(at, _) | Page::Code(at, _) | Page::Checking(at) = open.page {
        let agent = &open.agents[at].agent;
        // An error means that nothing waits.
        let _ = ask(&open.socket, "sign_in/cancel", json!({ "agent": agent })).await;
    }
}

#[cfg(test)]
#[path = "sign_in_view_tests.rs"]
mod tests;
