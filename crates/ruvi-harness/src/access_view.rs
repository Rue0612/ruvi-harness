//! The window where the user writes the command for an agent that asked for
//! access (harness decision `0102`). The agent's words are only shown: no
//! part of them gets to the field, to a choice or to the daemon.
//!
//! For a command that stopped because a file of it changed, the window shows
//! the change at once (decision `0112`).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::{
    Level, UiFieldSubmitParams, UiKeyParams, UiOpenResult, UiUpdateParams, View, ViewField, ViewId,
    ViewKey, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::access_rows::{Checked, Page, Row, Screen, screen};
use crate::daemon::Daemon;
use crate::mode::{choices, view_key};
use crate::models_view::ask;
use crate::team_list::Access;

const LABEL: &str = "Command you allow";
/// The key that takes a line, and what each page sends for it. A key that was
/// pressed on one page must not choose on the next.
const CHOOSE_KEY: &str = "<CR>";
const ON_WRITE: &str = "write";
const ON_ALLOW: &str = "allow";
const ON_STOPPED: &str = "stopped";
/// The keys of the last page's choices, and what they send.
const SHORTCUTS: [(&str, &str, &str, Row); 3] = [
    ("1", "once", "only this time", Row::Once),
    ("2", "always", "always", Row::Always),
    ("d", "deny", "deny", Row::Deny),
];
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 72;
const HEIGHT: u8 = 80;

/// The command that the user allows, as `access/answer` takes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Allowed {
    pub command: String,
    /// What the daemon saw when the user read it.
    pub seen: String,
    /// In the project from now on, and not only once.
    pub always: bool,
}

/// What the user did with a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Allowed(Allowed),
    Denied,
    /// Closed the window. The request still waits.
    Back,
}

/// When the daemon gets the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sends {
    /// Before the window closes, which stays open when it is refused.
    Now,
    /// Whoever opened the window sends it.
    Later,
}

struct Open {
    view: u64,
    sends: Sends,
    socket: Daemon,
    access: Access,
    page: Page,
    /// Taken by the answer. Without one, the window was closed.
    answered: oneshot::Sender<Answer>,
}

impl Open {
    fn screen(&self) -> Screen {
        screen(&self.access, &self.page)
    }

    fn view(&self) -> View {
        let Screen {
            title,
            lines,
            rows,
            field,
            cursor,
        } = self.screen();
        View {
            kind: ViewKind::Float,
            title: Some(title),
            lines,
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            field: field.map(|at| ViewField {
                label: LABEL.to_owned(),
                mask: None,
                at: Some(at),
            }),
            cursor,
            selectable: Some(choices(&rows, |row| *row == Row::Text)),
            keys: self.keys(),
            ..View::default()
        }
    }

    fn keys(&self) -> Vec<ViewKey> {
        let choose = |action| view_key(CHOOSE_KEY, action, "choose");
        match self.page {
            Page::Write { .. } => vec![choose(ON_WRITE)],
            Page::Busy(_) => Vec::new(),
            Page::Stopped(_) => vec![choose(ON_STOPPED)],
            Page::Allow(_) => {
                let more = SHORTCUTS.iter();
                let more = more.map(|(key, action, desc, _)| view_key(*key, action, desc));
                std::iter::once(choose(ON_ALLOW)).chain(more).collect()
            }
        }
    }

    /// What `action` on `line` does on the page that is open now.
    fn row(&self, action: &str, line: Option<usize>) -> Row {
        let on_line = || {
            let rows = self.screen().rows;
            line.and_then(|line| rows.get(line).copied())
        };
        let row = match self.page {
            Page::Write { .. } if action == ON_WRITE => on_line(),
            Page::Allow(_) if action == ON_ALLOW => on_line(),
            Page::Stopped(_) if action == ON_STOPPED => on_line(),
            Page::Allow(_) => {
                let its = SHORTCUTS.iter().find(|(_, name, ..)| *name == action);
                its.map(|(.., row)| *row)
            }
            _ => None,
        };
        row.unwrap_or(Row::Text)
    }
}

/// What a key does after the page is drawn.
enum Then {
    Draw,
    Look,
    Answer(Page, Row),
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct AccessView(Arc<Mutex<Option<Open>>>);

/// Tells the daemon the answer to `access`. Without `allow`, it is a no.
pub async fn send(socket: &Daemon, access: &Access, allow: Option<&Allowed>) -> Result<(), String> {
    let mut params = named(access);
    params["request"] = json!(access.request);
    params["allow"] = json!(allow);
    ask(socket, "access/answer", params).await.map(|_| ())
}

/// What the daemon says of a command, and of its files.
async fn checked(socket: &Daemon, method: &'static str, params: Value) -> Result<Checked, String> {
    let answer = ask(socket, method, params).await?;
    serde_json::from_value(answer).map_err(|err| err.to_string())
}

fn named(access: &Access) -> Value {
    json!({ "repoPath": access.repo_root, "id": access.id })
}

impl AccessView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window for `access`, in place of one for another request,
    /// and returns what the user did.
    pub async fn ask(&self, host: &Host, socket: Daemon, access: Access, sends: Sends) -> Answer {
        self.close(host, None).await;
        let (answered, answer) = oneshot::channel();
        let command = access.command.clone();
        let write = Page::Write {
            problem: None,
            wrote: None,
        };
        let mut open = Open {
            view: 0,
            sends,
            socket,
            access,
            page: command.map_or(write, Page::Busy),
            answered,
        };
        let changed = open.access.command.is_some();
        let view = open.view();
        let opened = host.request::<_, UiOpenResult>(methods::UI_OPEN, &view);
        match opened.await {
            Ok(opened) => {
                let view = opened.view.0;
                open.view = view;
                *self.lock() = Some(open);
                if changed {
                    self.look(host, view).await;
                }
            }
            Err(err) => {
                crate::plugin::show(host, true, Level::Error, err.message).await;
                return Answer::Back;
            }
        }
        answer.await.unwrap_or(Answer::Back)
    }

    /// Closes the window, if it is for the request `only`, or for any.
    pub async fn close(&self, host: &Host, only: Option<&Access>) {
        let its = |open: &mut Open| only.is_none_or(|access| *access == open.access);
        let open = self.lock().take_if(its);
        if let Some(open) = open {
            let view = ViewRef {
                view: ViewId(open.view),
            };
            let _ = host.request::<_, Value>(methods::UI_CLOSE, &view).await;
        }
    }

    /// Takes a `ui/closed`: the request waits on.
    pub fn closed(&self, params: &Value) {
        if let Ok(ViewRef { view: ViewId(view) }) = serde_json::from_value(params.clone()) {
            self.lock().take_if(|open| open.view == view);
        }
    }

    /// Takes the text of the field. `false` when it isn't of this window.
    pub fn submitted(&self, host: &Host, params: &Value) -> bool {
        let Ok(UiFieldSubmitParams {
            view: ViewId(view),
            text,
        }) = serde_json::from_value(params.clone())
        else {
            return false;
        };
        {
            let mut open = self.lock();
            let Some(open) = open.as_mut().filter(|open| open.view == view) else {
                return false;
            };
            if !matches!(open.page, Page::Write { .. }) {
                return true;
            }
            open.page = Page::Busy(text.clone());
        }
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move { this.check(&host, view, text).await });
        true
    }

    /// Takes a `ui/key`. `false` when it isn't of this window.
    pub fn key(&self, host: &Host, params: &Value) -> bool {
        let Ok(UiKeyParams {
            view: ViewId(view),
            action,
            line,
            ..
        }) = serde_json::from_value(params.clone())
        else {
            return false;
        };
        let then = {
            let mut open = self.lock();
            let Some(open) = open.as_mut().filter(|open| open.view == view) else {
                return false;
            };
            let row = open.row(&action, line);
            let before = open.page.clone();
            let command = match &before {
                Page::Allow(checked) => checked.command.clone(),
                Page::Write { .. } | Page::Busy(_) | Page::Stopped(_) => String::new(),
            };
            match row {
                Row::Text | Row::Read => return true,
                Row::Again => {
                    open.page = Page::Busy(open.access.command.clone().unwrap_or_default());
                    Then::Look
                }
                Row::Change => {
                    open.page = Page::Write {
                        problem: None,
                        wrote: Some(command),
                    };
                    Then::Draw
                }
                // Nothing can be chosen while the answer is on its way.
                Row::Once | Row::Always | Row::Deny => {
                    open.page = Page::Busy(command);
                    Then::Answer(before, row)
                }
            }
        };
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            this.draw(&host, view).await;
            match then {
                Then::Draw => {}
                Then::Look => this.look(&host, view).await,
                Then::Answer(page, row) => this.answer(&host, view, page, row).await,
            }
        });
        true
    }

    /// Draws the window `view` as it is now, while it is open.
    async fn draw(&self, host: &Host, view: u64) {
        let update = {
            let open = self.lock();
            let open = open.as_ref().filter(|open| open.view == view);
            open.map(|open| UiUpdateParams {
                view: ViewId(view),
                content: open.view(),
            })
        };
        if let Some(update) = update {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        }
    }

    /// Goes to `page`, if the window `view` is still open.
    async fn show(&self, host: &Host, view: u64, page: Page) {
        if let Some(open) = self.lock().as_mut().filter(|open| open.view == view) {
            open.page = page;
        }
        self.draw(host, view).await;
    }

    /// The daemon and the request of the window `view`.
    fn about(&self, view: u64) -> Option<(Daemon, Access, Sends)> {
        let open = self.lock();
        let open = open.as_ref().filter(|open| open.view == view)?;
        Some((open.socket.clone(), open.access.clone(), open.sends))
    }

    /// Asks the daemon about the command `text`, and shows the exact one it
    /// would allow.
    async fn check(&self, host: &Host, view: u64, text: String) {
        let Some((socket, access, _)) = self.about(view) else {
            return;
        };
        self.draw(host, view).await;
        let mut params = named(&access);
        params["command"] = json!(text);
        let page = match checked(&socket, "access/check", params).await {
            Ok(checked) => Page::Allow(checked),
            Err(problem) => Page::Write {
                problem: Some(problem),
                wrote: Some(text),
            },
        };
        self.show(host, view, page).await;
    }

    /// Asks the daemon what changed in the files of the command that stopped.
    async fn look(&self, host: &Host, view: u64) {
        let Some((socket, access, _)) = self.about(view) else {
            return;
        };
        let mut params = named(&access);
        params["request"] = json!(access.request);
        let checked = checked(&socket, "access/changed", params).await;
        let page = checked.map_or_else(Page::Stopped, Page::Allow);
        self.show(host, view, page).await;
    }

    /// Tells the daemon what the user chose on `page`, unless that is for
    /// later, and closes.
    async fn answer(&self, host: &Host, view: u64, page: Page, row: Row) {
        let Some((socket, access, sends)) = self.about(view) else {
            return;
        };
        let allow = match (page, row) {
            (Page::Allow(checked), Row::Once | Row::Always) => Some(Allowed {
                command: checked.command,
                seen: checked.seen,
                always: row == Row::Always,
            }),
            _ => None,
        };
        if sends == Sends::Now
            && let Err(problem) = send(&socket, &access, allow.as_ref()).await
        {
            if access.command.is_some() {
                return self.show(host, view, Page::Stopped(problem)).await;
            }
            let problem = Some(problem);
            let wrote = allow.map(|allow| allow.command);
            return self.show(host, view, Page::Write { problem, wrote }).await;
        }
        let answer = allow.map_or(Answer::Denied, Answer::Allowed);
        let open = self.lock().take_if(|open| open.view == view);
        if let Some(open) = open {
            let view = ViewRef { view: ViewId(view) };
            let _ = host.request::<_, Value>(methods::UI_CLOSE, &view).await;
            let _ = open.answered.send(answer);
        }
    }
}

#[cfg(test)]
#[path = "access_view_tests.rs"]
mod tests;
