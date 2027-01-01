//! The window with everything that waits for the user in a project or in one
//! of its teams (harness decision `0137`). A key marks an answer, another one
//! sends those that are marked, and nothing else does.
//!
//! The marks are only in memory: closing the window forgets them.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::{
    Level, UiKeyParams, UiResizedParams, UiUpdateParams, ViewId, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::access_view::{self, Sends};
use crate::chat::Chats;
use crate::chat_questions::Questions;
use crate::daemon::Daemon;
use crate::models_view::ask;
use crate::singleton_float::{self, FloatState};
use crate::team_list::Access;
use crate::team_waits::TeamWaits;
use crate::waits_cards::{
    ALLOW, Answer, CANCEL, CHANGE, CONFIRM, Choice, DENY, OPEN, SEND, WRITE, next_minute,
};
use crate::waits_list::{Everything, Goes, Request, Scope, Takes, What};

#[path = "waits_view_state.rs"]
mod state;

use state::{Open, Pending};

/// The last release of Ruvi whose windows send a key at once, also for what
/// was not on the screen. The ones after it wait (Ruvi decision `0142`).
const LAST_THAT_DOES_NOT_WAIT: [u32; 3] = [0, 5, 0];
/// Why the window doesn't open in one of those.
pub const OLD_RUVI: &str = "answering what waits in one window needs a newer Ruvi: update it";

/// Whether the Ruvi of `version` sends the key of an answer only once the
/// user could read what it answers. One that can't be told doesn't.
pub fn waits_for_reading(version: &str) -> bool {
    let parts: Option<Vec<u32>> = version.split('.').map(|part| part.parse().ok()).collect();
    parts.is_some_and(|parts| parts.len() == 3 && parts > LAST_THAT_DOES_NOT_WAIT.to_vec())
}

/// What the window is about, and what it asks.
#[derive(Clone)]
pub struct About {
    pub scope: Scope,
    /// What its project or team is called.
    pub name: String,
    pub keys: KeysConfig,
    pub waits: TeamWaits,
    pub chats: Chats,
    pub socket: Daemon,
}

impl About {
    pub(crate) fn everything(&self) -> Everything {
        self.waits.everything(&self.chats, &self.scope)
    }
}

/// What a key of the window did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pressed {
    /// All that it does is in the window.
    Handled,
    /// The window closed. This opens now.
    Open(String, Goes),
}

/// Gives the answer to `request` to who waits for it.
async fn tell(about: &About, request: &Request, choice: &Choice) -> Result<(), String> {
    match &request.what {
        What::Call { ask: call, answer } => {
            let allow = *choice == Choice::Allow;
            let (method, mut params) = match answer {
                Takes::Chat { number, .. } => {
                    return about.chats.questions.answer(*number, allow);
                }
                Takes::Daemon(method, params) => (*method, params.clone()),
            };
            params["hash"] = json!(call.hash);
            params["allow"] = json!(allow);
            ask(&about.socket, method, params).await.map(|_| ())
        }
        What::Access(access) => {
            let allow = match choice {
                Choice::Command(allowed) => Some(allowed),
                Choice::Allow | Choice::Deny => None,
            };
            access_view::send(&about.socket, access, allow).await
        }
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct WaitsView {
    open: Arc<Mutex<Option<Open>>>,
    /// One drawing at a time, so that the last one has the last news.
    drawing: Arc<tokio::sync::Mutex<()>>,
    /// One answer at a time, in the order that the user sent them.
    sending: Arc<tokio::sync::Mutex<()>>,
}

impl WaitsView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window, or shows another project or team in the open one.
    pub async fn show(&self, host: &Host, about: About) {
        let next = {
            let mut slot = self.lock();
            if let Some(open) = slot.as_mut()
                && open.marked_count() > 0
            {
                if open.about.scope == about.scope {
                    open.about = about;
                    open.look();
                } else {
                    open.pending = Some(Pending::Switch(Box::new(about)));
                }
                None
            } else {
                Some((about, slot.is_some()))
            }
        };
        let Some((about, is_followed)) = next else {
            self.draw(host).await;
            return;
        };
        let (waits, questions) = (about.waits.clone(), about.chats.questions.clone());
        let open = Open::new(about);
        if let Some((view, cols)) = Box::pin(singleton_float::show(&self.open, host, open)).await {
            self.lay_out(view, cols);
        }
        self.draw(host).await;
        if !is_followed {
            tokio::spawn(self.clone().follow(host.clone(), waits, questions));
        }
    }

    /// Shows what changes until the window closes.
    async fn follow(self, host: Host, waits: TeamWaits, questions: Questions) {
        let mut heard = waits.changed().listen();
        let mut asked = questions.news().listen();
        loop {
            let soon = {
                let mut open = self.lock();
                let Some(open) = open.as_mut() else {
                    return;
                };
                open.look();
                next_minute(&open.all, Instant::now())
            };
            self.draw(&host).await;
            tokio::select! {
                news = heard.changed() => if news.is_err() { return },
                news = asked.changed() => if news.is_err() { return },
                () = tokio::time::sleep(soon.unwrap_or_default()), if soon.is_some() => {}
            }
        }
    }

    /// Has Ruvi show what the window says now, when it shows something else.
    async fn draw(&self, host: &Host) {
        let _one = self.drawing.lock().await;
        let update = {
            let mut open = self.lock();
            let Some(open) = open.as_mut() else {
                return;
            };
            let before = open.drawn.take();
            let content = open.render();
            if before.as_ref() == Some(&content) {
                return;
            }
            UiUpdateParams {
                view: open.view,
                content,
            }
        };
        let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
    }

    fn lay_out(&self, view: ViewId, cols: u16) {
        if let Some(open) = self.lock().as_mut().filter(|open| open.view == view) {
            open.cols = Some(cols);
        }
    }

    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        if let Ok(params) = serde_json::from_value::<UiResizedParams>(params.clone()) {
            self.lay_out(params.view, params.cols);
            self.draw_soon(host);
        }
    }

    fn draw_soon(&self, host: &Host) {
        let (view, host) = (self.clone(), host.clone());
        tokio::spawn(async move { view.draw(&host).await });
    }

    /// Takes a `ui/closed`. Forgets marks, sends nothing, and notices if any
    /// unsent marks were discarded.
    pub fn closed(&self, host: &Host, params: &Value) {
        let Ok(ViewRef { view }) = serde_json::from_value(params.clone()) else {
            return;
        };
        let dropped = self
            .lock()
            .take_if(|open| open.view == view)
            .map_or(0, |open| open.marked_count());
        if dropped > 0 {
            let noun = if dropped == 1 { "mark" } else { "marks" };
            let message = format!("discarded {dropped} unsent {noun}; nothing was sent");
            let host = host.clone();
            tokio::spawn(async move {
                crate::plugin::show(&host, true, Level::Info, message).await;
            });
        }
    }

    fn close_and_open(host: &Host, view: ViewId, id: String, goes: Goes) -> Pressed {
        let host = host.clone();
        tokio::spawn(async move {
            let view = ViewRef { view };
            let _ = host.request::<_, Value>(methods::UI_CLOSE, &view).await;
        });
        Pressed::Open(id, goes)
    }

    /// Takes a `ui/key` of this window. `None` when it isn't its own.
    pub fn key(&self, host: &Host, params: &Value) -> Option<Pressed> {
        let UiKeyParams {
            view, action, card, ..
        } = serde_json::from_value(params.clone()).ok()?;
        let mut slot = self.lock();
        let open = slot.as_mut().filter(|open| open.view == view)?;
        // By name: another card can be on its line by now.
        let id = card.unwrap_or_default();
        match action.as_str() {
            ALLOW => open.mark(&id, Choice::Allow),
            DENY => open.mark(&id, Choice::Deny),
            WRITE | CHANGE => {
                if let Some(access) = open.wanted(&id, &action) {
                    let writes = self
                        .clone()
                        .write(host.clone(), open.about.clone(), id, access);
                    tokio::spawn(writes);
                }
            }
            SEND => {
                let marked = open.take_marked();
                let sends = self.clone().send(host.clone(), open.about.clone(), marked);
                tokio::spawn(sends);
            }
            OPEN => {
                if let Some(goes) = open.all.goes(&id) {
                    if open.marked_count() == 0 {
                        *slot = None;
                        return Some(Self::close_and_open(host, view, id, goes));
                    }
                    open.pending = Some(Pending::Open { id, goes });
                }
            }
            CONFIRM => match open.pending.take() {
                Some(Pending::Open { id, goes }) => {
                    *slot = None;
                    return Some(Self::close_and_open(host, view, id, goes));
                }
                Some(Pending::Switch(about)) => open.switch(*about),
                None => {}
            },
            CANCEL => open.pending = None,
            _ => {}
        }
        drop(slot);
        self.draw_soon(host);
        Some(Pressed::Handled)
    }

    /// Opens the window where the user writes the command for the request
    /// `id`, or reads what changed in it. What they choose there is a mark
    /// here, and that window closes when the request is over.
    async fn write(self, host: Host, about: About, id: String, access: Access) {
        let window = &about.chats.access;
        let mut heard = about.waits.changed().listen();
        let asked = window.ask(&host, about.socket.clone(), access.clone(), Sends::Later);
        tokio::pin!(asked);
        let answer = loop {
            tokio::select! {
                answer = &mut asked => break answer,
                _ = heard.changed() => {
                    if !self.has(&id) {
                        window.close(&host, Some(&access)).await;
                    }
                }
            }
        };
        let choice = match answer {
            access_view::Answer::Allowed(allowed) => Choice::Command(allowed),
            access_view::Answer::Denied => Choice::Deny,
            access_view::Answer::Back => return,
        };
        if let Some(open) = self.lock().as_mut() {
            // The same choice again is no key that takes it off.
            if open.answers.get(&id) != Some(&Answer::Marked(choice.clone())) {
                open.mark(&id, choice);
            }
        }
        self.draw(&host).await;
    }

    /// Gives the daemon each answer, one after the other. One that fails
    /// doesn't stop the others.
    async fn send(self, host: Host, about: About, marked: Vec<(Request, Choice)>) {
        if marked.is_empty() {
            return;
        }
        let _one = self.sending.lock().await;
        let mut failed = Vec::new();
        for (request, choice) in &marked {
            let answer = match tell(&about, request, choice).await {
                Ok(()) => Answer::Sent(choice.clone()),
                Err(why) => {
                    failed.push((request, why.clone()));
                    Answer::Failed(why)
                }
            };
            if let Some(open) = self.lock().as_mut()
                && open.about.scope == about.scope
            {
                open.sent += usize::from(matches!(answer, Answer::Sent(_)));
                // The request can be gone by now.
                if let Some(known) = open.answers.get_mut(&request.id) {
                    *known = answer;
                }
            }
            self.draw(&host).await;
        }
        about
            .waits
            .refresh(&host, &about.chats, &about.socket)
            .await;
        // What the window doesn't say any more is told here.
        for (request, why) in failed {
            if !self.has(&request.id) {
                let agent = &request.agent;
                let message = format!("your answer to {agent} did not arrive: {why}");
                crate::plugin::show(&host, true, Level::Warn, message).await;
            }
        }
    }

    /// Whether the window has the request `id`, which still waits.
    fn has(&self, id: &str) -> bool {
        let open = self.lock();
        let all = open.as_ref().map(|open| open.about.everything());
        all.is_some_and(|all| all.request(id).is_some())
    }
}

#[cfg(test)]
#[path = "waits_view_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "waits_write_tests.rs"]
mod write_tests;
