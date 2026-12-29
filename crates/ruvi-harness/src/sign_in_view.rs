//! The window of sign-ins (harness ADR `0058`): who the agents are signed in
//! as, and signing them in and out. The daemon runs the provider's program,
//! and Ruvi opens the browser after asking.

use crate::daemon::Daemon;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::client::ClientError;

use crate::daemon::DaemonClient;
use ruvi_harnessd::supervisor::CANCELLED;
use ruvi_harnessd::supervisor_sign_in::SIGN_IN_OPEN;
use ruvi_plugin_sdk::protocol::{
    BrowserOpenParams, BrowserOpenResult, Capability, FieldMask, Level, METHOD_NOT_FOUND,
    PERMISSION_DENIED, UiFieldSubmitParams, UiKeyParams, UiOpenResult, UiResizedParams,
    UiUpdateParams, View, ViewField, ViewId, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::mode::view_key;
use crate::models_view::ask;
use crate::sign_in_rows::{Browser, Page, Row, Screen, SignIn, screen};

/// What the window sends for the key that takes a line.
const CHOOSE: &str = "choose";
/// The key that does.
const CHOOSE_KEY: &str = "<CR>";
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
        screen(&self.agents, &self.page, problem, self.cols)
    }

    fn view(&mut self) -> View {
        let Screen {
            title,
            lines,
            rows,
            field,
            address,
            ..
        } = self.screen();
        self.rows = rows;
        View {
            kind: ViewKind::Float,
            title: Some(title),
            lines,
            width: Some(WIDTH),
            height: Some(if address { ADDRESS_HEIGHT } else { HEIGHT }),
            list: true,
            field: field.map(|at| ViewField {
                label: CODE_LABEL.to_owned(),
                mask: Some(FieldMask::AllButStart),
                at: Some(at),
            }),
            cursor: self.rows.iter().position(|row| *row != Row::Text),
            keys: vec![view_key(CHOOSE_KEY, CHOOSE, "choose")],
        }
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct SignInView {
    open: Arc<Mutex<Option<Open>>>,
    /// How many times each agent was signed in here.
    signed_in: Arc<watch::Sender<HashMap<String, u64>>>,
}

/// Who is signed in, for each agent with a login that the harness keeps.
pub(crate) async fn list(socket: &Daemon) -> Result<Vec<SignIn>, String> {
    let mut answer = ask(socket, "sign_in/list", json!({})).await?;
    serde_json::from_value(answer["signIns"].take()).map_err(|err| err.to_string())
}

impl SignInView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window: on `agent`, on the only one there is, or on them all.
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
        let view = open.view();
        match host
            .request::<_, UiOpenResult>(methods::UI_OPEN, &view)
            .await
        {
            Ok(UiOpenResult {
                view: ViewId(view),
                cols,
                ..
            }) => {
                open.view = view;
                *self.lock() = Some(open);
                if let Some(cols) = cols {
                    self.lay_out(host, view, cols);
                }
            }
            Err(err) => crate::plugin::show(host, true, Level::Error, err.message).await,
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
            let mut content = shown.view();
            // The user's line stays theirs.
            content.cursor = None;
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

    /// Follows how many times each agent was signed in, from any window.
    pub fn signed_in(&self) -> watch::Receiver<HashMap<String, u64>> {
        self.signed_in.subscribe()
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
        } = serde_json::from_value(params.clone()).ok()?;
        let open = self.lock();
        let open = open.as_ref().filter(|o| o.view == view)?;
        let row = line.and_then(|line| open.rows.get(line)).copied();
        Some(row.filter(|_| action == CHOOSE).unwrap_or(Row::Text))
    }

    /// Does what `row` says. Returns whether who is signed in may have
    /// changed.
    pub async fn take(&self, host: &Host, row: Row) -> bool {
        match row {
            Row::Text => {}
            Row::Show(at) => self.change(host, |open| open.page = Page::Agent(at)).await,
            Row::Start(at) => {
                self.start(host, at, false).await;
                return true;
            }
            Row::OpenAgain => self.browse(host).await,
            Row::ShowAddress => self.show_address(host).await,
            Row::PasteCode(at) => {
                // Starting again ends the sign-in that waits for the browser.
                self.start(host, at, true).await;
                return true;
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

    /// The code in a `ui/field/submit` of this window, for
    /// [`Self::send_code`]. `None` when it isn't its own.
    pub fn field(&self, params: &Value) -> Option<String> {
        let UiFieldSubmitParams {
            view: ViewId(view),
            text,
        } = serde_json::from_value(params.clone()).ok()?;
        let open = self.lock();
        let open = open.as_ref().filter(|o| o.view == view)?;
        matches!(open.page, Page::Code(..)).then_some(text)
    }

    /// Gives the pasted `code` to the sign-in that waits for one.
    pub async fn send_code(&self, host: &Host, code: String) {
        let waits = self.lock().as_ref().and_then(|open| match &open.page {
            Page::Code(at, browser) => Some((*at, browser.clone())),
            _ => None,
        });
        let Some((at, browser)) = waits else { return };
        let Some((socket, agent)) = self.place(at) else {
            return;
        };
        self.change(host, |open| {
            open.page = Page::Checking(at);
            open.problem = None;
        })
        .await;
        let sent = ask(
            &socket,
            "sign_in/code",
            json!({ "agent": agent, "code": code }),
        )
        .await;
        // How the sign-in ends comes from `sign_in/start`. A code that the
        // daemon didn't take leaves it waiting.
        if let Err(problem) = sent {
            self.change(host, |open| {
                if open.page == Page::Checking(at) {
                    open.page = Page::Code(at, browser);
                    open.problem = Some(problem);
                }
            })
            .await;
        }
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

    async fn show_address(&self, host: &Host) {
        let address = self.lock().as_ref().and_then(|open| open.address.clone());
        if let Some(address) = address {
            self.browser(host, Browser::ByHand(address)).await;
        }
    }

    /// Asks Ruvi to open the page of the sign-in that waits.
    async fn browse(&self, host: &Host) {
        let address = self.lock().as_ref().and_then(|open| open.address.clone());
        let Some(url) = address else { return };
        self.browser(host, Browser::Asking).await;
        let params = BrowserOpenParams { url: url.clone() };
        let answer = host
            .request::<_, BrowserOpenResult>(methods::BROWSER_OPEN, &params)
            .await;
        let browser = match answer {
            Ok(BrowserOpenResult { opened: true }) => Browser::Opened,
            Ok(BrowserOpenResult { opened: false }) => Browser::Refused,
            Err(err) => {
                let why = match err.code {
                    METHOD_NOT_FOUND => "this Ruvi can't open it, so update Ruvi".to_owned(),
                    PERMISSION_DENIED => format!(
                        "add \"{}\" to allow in [plugin.ruvi-harness]",
                        Capability::OpenLinks.name()
                    ),
                    _ => err.message,
                };
                Browser::Failed(why, url)
            }
        };
        self.browser(host, browser).await;
    }

    /// Shows how the page got to the browser, while the sign-in still waits.
    async fn browser(&self, host: &Host, now: Browser) {
        self.change(host, |open| {
            if let Page::Waiting(_, browser) | Page::Code(_, browser) = &mut open.page {
                *browser = now;
            }
        })
        .await;
    }

    async fn sign_out(&self, host: &Host, at: usize) {
        let Some((socket, agent)) = self.place(at) else {
            return;
        };
        let answer = ask(&socket, "sign_in/end", json!({ "agent": agent })).await;
        self.ended(host, at, answer).await;
    }

    async fn close(&self, host: &Host) {
        let Some(open) = self.lock().take() else {
            return;
        };
        let params = ViewRef {
            view: ViewId(open.view),
        };
        let _ = host.request::<_, Value>(methods::UI_CLOSE, &params).await;
        cancel(&open).await;
    }

    /// Takes a `ui/closed`: a sign-in that waits is cancelled.
    pub fn closed(&self, params: &Value) {
        let Ok(ViewRef { view: ViewId(view) }) = serde_json::from_value(params.clone()) else {
            return;
        };
        if let Some(open) = self.lock().take_if(|open| open.view == view) {
            tokio::spawn(async move { cancel(&open).await });
        }
    }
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
