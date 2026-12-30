//! `:Harness` and `:HarnessNew`: the project's chat (harness decision
//! `0110`), and the start screen for a separate agent (`0022`).

use ruvi_plugin_sdk::protocol::{Level, PERMISSION_DENIED};
use ruvi_plugin_sdk::tokio::host::Host;

use super::tabs::open_chat;
use super::{Plugin, Session, show};
use crate::chat::{Target, project};
use crate::home::{About, Home};
use crate::models_rows::Role;

impl Plugin {
    /// Opens the home tab. `at_start` answers `home/show`: Ruvi refuses it
    /// once the user started working, which is no problem to tell.
    pub(super) fn open_home(&self, about: About, at_start: bool) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("home")) else {
            return;
        };
        let (home, host) = (self.home.clone(), self.host.clone());
        tokio::spawn(async move { show_home(home, host, session, (about, at_start)).await });
    }

    /// Goes to the project's chat, where the user left it. The start screen
    /// takes the first message of a project that has none, and says what is
    /// wrong when the daemon doesn't answer.
    pub(super) fn open_project(&self) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("chat")) else {
            return;
        };
        let (home, host, chats) = (self.home.clone(), self.host.clone(), self.chats.clone());
        let start = self.chat_start();
        tokio::spawn(async move {
            if let Some(root) = session.root.clone() {
                let target = Target::of_project(root, session.socket());
                let its = target.clone();
                let found = tokio::task::spawn_blocking(move || project::look(&its, false)).await;
                if found.is_ok_and(|found| found.is_ok_and(|chat| chat.is_there)) {
                    return open_chat(host, chats, target, start).await;
                }
            }
            show_home(home, host, session, (About::Project, false)).await;
        });
    }

    /// Opens the window of AI models on those for the project's chat.
    pub(super) fn show_project_models(&self) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("models")) else {
            return;
        };
        let (view, host) = (self.windows.models.clone(), self.host.clone());
        let (socket, keys) = (session.socket(), session.config.keys.clone());
        tokio::spawn(async move {
            view.show_role(&host, socket, keys, Role::Orchestrator)
                .await;
        });
    }
}

async fn show_home(home: Home, host: Host, session: Session, (about, at_start): (About, bool)) {
    let opened = home.open(&host, session.place(), &session.config, (about, at_start));
    match opened.await {
        Err(err) if !(at_start && err.code == PERMISSION_DENIED) => {
            let message = format!("cannot open the home: {}", err.message);
            show(&host, true, Level::Error, message).await;
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "plugin_project_tests.rs"]
mod tests;
