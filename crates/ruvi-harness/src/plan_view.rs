//! The window with the pages of a plan (harness decision `0045`), and which
//! pages the user read. Ruvi says when all of a page was on the screen
//! (harness decision `0152`). A page is known by its hash, so one that changes
//! has to be read again.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::{
    Level, UiClosedParams, UiKeyParams, UiUpdateParams, View, ViewId, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::Value;

use crate::chat::Chats;
use crate::mode::view_key;
use crate::plan_pages::Plan;
use crate::singleton_float;
use crate::team_list::Teams;

const NEXT: &str = "next";
const PREVIOUS: &str = "previous";
/// Size of the window, in percent of the screen.
const WHOLE: u8 = 100;

/// The open window.
struct Open {
    view: u64,
    plan: Plan,
    /// The goal's name.
    name: String,
    page: usize,
    keys: KeysConfig,
}

#[derive(Default)]
struct State {
    open: Option<Open>,
    /// The hashes of the pages that were on the screen from top to bottom.
    read: HashSet<String>,
}

/// The window, when it is open, and what was read while this Ruvi runs.
#[derive(Clone, Default)]
pub struct PlanView {
    state: Arc<Mutex<State>>,
}

impl Open {
    fn list(&self) -> View {
        let mut keys = Vec::new();
        if self.page + 1 < self.plan.pages() {
            keys.push(view_key(&self.keys.next_page, NEXT, "next"));
        }
        if self.page > 0 {
            keys.push(view_key(&self.keys.previous_page, PREVIOUS, "previous"));
        }
        View {
            kind: ViewKind::Float,
            title: Some(format!("{} › {}", self.name, self.plan.title(self.page))),
            lines: self.plan.lines(self.page),
            width: Some(WHOLE),
            height: Some(WHOLE),
            list: false,
            page: self.plan.hash_of(self.page).cloned(),
            keys,
            ..View::default()
        }
    }
}

impl State {
    /// Notes that all of the page with the hash `page` was on the screen.
    /// `false` when it is none of the open plan, or was read before.
    fn note(&mut self, page: Option<String>) -> bool {
        let Some((open, page)) = self.open.as_ref().zip(page) else {
            return false;
        };
        let known = (0..open.plan.pages()).any(|at| open.plan.hash_of(at) == Some(&page));
        known && self.read.insert(page)
    }
}

impl PlanView {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Marks in `teams` what the user read.
    pub fn mark(&self, teams: &mut Teams) {
        teams.mark(&self.lock().read);
    }

    /// Whether the user read the page with `hash`.
    pub fn is_read(&self, hash: &str) -> bool {
        self.lock().read.contains(hash)
    }

    /// Opens `plan`, of the goal `name`, on the page of `task`.
    pub async fn show(
        &self,
        host: &Host,
        plan: Plan,
        (name, task): (String, Option<&str>),
        keys: KeysConfig,
    ) {
        let page = plan.page_of(task);
        let mut open = Open {
            view: 0,
            plan,
            name,
            page,
            keys,
        };
        let list = open.list();
        match host.request::<_, ViewRef>(methods::UI_OPEN, &list).await {
            Ok(ViewRef { view: ViewId(view) }) => {
                open.view = view;
                let before = self.lock().open.replace(open);
                if let Some(before) = before {
                    singleton_float::close(host, ViewId(before.view)).await;
                }
            }
            Err(err) => crate::plugin::show(host, true, Level::Error, err.message).await,
        }
    }

    /// Takes a `ui/key`: turns the page. `false` when it is of another
    /// window.
    pub fn key(&self, host: &Host, chats: &Chats, params: &Value) -> bool {
        let Ok(UiKeyParams {
            view: ViewId(view),
            action,
            read,
            ..
        }) = UiKeyParams::deserialize(params)
        else {
            return false;
        };
        let mut state = self.lock();
        if state.open.as_ref().is_none_or(|open| open.view != view) {
            return false;
        }
        if state.note(read) {
            chats.news().tell();
        }
        let Some(open) = state.open.as_mut() else {
            return true;
        };
        open.page = match action.as_str() {
            NEXT => (open.page + 1).min(open.plan.pages() - 1),
            PREVIOUS => open.page.saturating_sub(1),
            _ => return true,
        };
        let list = open.list();
        drop(state);
        let host = host.clone();
        tokio::spawn(async move {
            let update = UiUpdateParams {
                view: ViewId(view),
                content: list,
            };
            let turned = host.request::<_, Value>(methods::UI_UPDATE, &update);
            if let Err(err) = turned.await {
                eprintln!("ruvi-harness: cannot turn the page: {err}");
            }
        });
        true
    }

    /// Takes a `ui/closed`.
    pub fn closed(&self, chats: &Chats, params: &Value) {
        let Ok(UiClosedParams {
            view: ViewId(view),
            read,
        }) = UiClosedParams::deserialize(params)
        else {
            return;
        };
        let mut state = self.lock();
        if state.open.as_ref().is_some_and(|open| open.view == view) {
            if state.note(read) {
                chats.news().tell();
            }
            state.open = None;
        }
    }
}

#[cfg(test)]
#[path = "plan_view_tests.rs"]
mod tests;
