//! The start screen as the first message to the project's chat (harness
//! decision `0110`), and where `:Harness` goes.

use std::path::PathBuf;

use ruvi_harnessd::project_chat::TITLE;
use ruvi_plugin_sdk::protocol::{HomeItem, HomeItemKind, Span, Style, ViewKey, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use super::{CHATS, Home, PLACEHOLDER, SEPARATOR, SWITCH_AGENT, State};
use crate::chat::{self, Start, Target, project};
use crate::home_facts::Place;
use crate::home_launch::Launch;
use crate::mode::{Mode, span, view_key};
use crate::models_rows::Choice;
use ruvi_harnessd::config::KeysConfig;

/// What the menu sends for a separate agent.
pub const NEW_AGENT: &str = "new_agent";
/// Shown while the first message is on its way.
const OPENING: &str = "Opening the project's chat…";

/// Who gets what the user writes in the start screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum About {
    /// A new agent, in a chat of its own.
    #[default]
    Agent,
    /// The project's chat.
    Project,
}

impl About {
    pub(super) const fn placeholder(self) -> &'static str {
        match self {
            Self::Agent => PLACEHOLDER,
            Self::Project => project::PLACEHOLDER,
        }
    }

    /// The keys of the box. The project's chat has no mode.
    pub(super) fn keys(self, keys: &KeysConfig) -> Vec<ViewKey> {
        let chats = view_key(&keys.open_chats, CHATS, "chats");
        match self {
            Self::Agent => vec![
                Mode::key(&keys.switch_mode),
                view_key(&keys.switch_agent, SWITCH_AGENT, "agent"),
                chats,
            ],
            Self::Project => vec![chats],
        }
    }
}

/// Which AI answers in the project's chat, and why when none does. Blocks.
pub(crate) fn project_ai(place: &Place) -> Option<Choice> {
    let target = Target::of_project(place.root.clone()?, place.socket.clone());
    project::look(&target, false).ok()?.ai
}

impl State {
    /// Under the box: where the text goes, and which AI answers.
    pub(super) fn project_status(&self) -> Vec<Span> {
        let mut status = vec![span(TITLE, Style::Info)];
        if let Some(ai) = &self.project_ai {
            status.push(span(SEPARATOR, Style::Muted));
            status.push(span(ai.name(), Style::Muted));
        }
        status
    }

    /// The menu's line for a separate agent. It takes the text of the box
    /// only when that is where the text goes.
    pub(super) fn new_agent(&self, line: HomeItem) -> HomeItem {
        match self.about {
            About::Agent => line,
            About::Project => HomeItem {
                kind: HomeItemKind::Action,
                action: NEW_AGENT.to_owned(),
                ..line
            },
        }
    }
}

impl Home {
    /// Closes the open start screen when it is not `about` this: each has
    /// its own keys.
    pub(super) async fn make_way(&self, host: &Host, about: About) {
        let other = self.lock().take_if(|state| state.about != about);
        if let Some(other) = other {
            other.stop_animation.notify_one();
            let close = json!({ "tab": other.tab });
            let _ = host.request::<_, Value>(methods::HOME_CLOSE, &close).await;
        }
    }
}

impl Launch {
    /// Shows that the first message is on its way to the project's chat.
    pub(super) fn talk(self, root: PathBuf, place: Place, start: Start) {
        self.home.change(self.tab, |state| {
            state.message = Some(span(OPENING, Style::Muted));
        });
        tokio::spawn(self.first_message(root, place, start));
    }

    /// Makes the project's chat, opens it and sends it the text.
    async fn first_message(self, root: PathBuf, place: Place, start: Start) {
        let target = Target::of_project(root, place.socket);
        let its = target.clone();
        let made = tokio::task::spawn_blocking(move || project::create(&its)).await;
        let worktree = match made.unwrap_or_else(|err| Err(err.to_string())) {
            Ok(worktree) => worktree,
            Err(problem) => return self.fail(problem),
        };
        match chat::open(&self.host, &self.chats, target, worktree, start).await {
            Ok(chat) => self.send(chat).await,
            Err(err) => self.fail(format!("The chat did not open: {}", err.message)),
        }
    }
}
