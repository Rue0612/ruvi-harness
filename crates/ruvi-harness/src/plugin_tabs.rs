//! The tabs and windows the plugin opens: the home, chats and the list of
//! worktrees.

use std::path::PathBuf;

use serde_json::Value;

use super::{Plugin, Session, show};
use crate::chat;
use crate::protocol::{Level, PERMISSION_DENIED};

impl Plugin {
    /// Takes a `ui/input/submit`, from the home's box or a chat's.
    pub(super) fn submit(&self, params: Value) {
        let place = self.session.as_ref().map(Session::place);
        let taken = place.is_some_and(|p| self.home.submit(&self.host, &self.chats, &p, &params));
        if !taken {
            self.chats.submit(&self.host, params);
        }
    }

    /// Opens the home tab. `at_start` answers `home/show`: Ruvi refuses it
    /// once the user started working, which is no problem to tell.
    pub(super) fn open_home(&self, at_start: bool) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("home")) else {
            return;
        };
        let (home, host) = (self.home.clone(), self.host.clone());
        tokio::spawn(async move {
            let opened = home.open(&host, session.place(), &session.config, at_start);
            match opened.await {
                Err(err) if !(at_start && err.code == PERMISSION_DENIED) => {
                    let message = format!("cannot open the home: {}", err.message);
                    show(&host, true, Level::Error, message).await;
                }
                _ => {}
            }
        });
    }

    /// Lists the project's worktrees in a window.
    pub(super) fn list_worktrees(&self) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("worktrees")) else {
            return;
        };
        let (view, host) = (self.worktrees.clone(), self.host.clone());
        tokio::spawn(async move { view.show(&host, root, session.socket()).await });
    }

    /// Opens a chat tab with running agent `id`, off the message loop. The
    /// tab needs the `ui` grant, and the agent must run.
    pub(super) fn chat(&self, id: String, project_root: PathBuf, socket: PathBuf) {
        if !self.needs_ui("chat") {
            return;
        }
        let keys = self.session.as_ref().map(|s| s.config.keys.clone());
        let start = chat::Start {
            mode_key: keys.unwrap_or_default().switch_mode,
            ..chat::Start::default()
        };
        let (host, chats) = (self.host.clone(), self.chats.clone());
        let target = chat::Target {
            id,
            project_root,
            socket,
        };
        let opened = format!("{}: chat opened in a new tab", target.id);
        tokio::spawn(async move {
            let lookup = target.clone();
            let (level, message) =
                match tokio::task::spawn_blocking(move || chat::locate(&lookup)).await {
                    Ok(Ok(worktree)) => match chat::open(&host, &chats, target, worktree, start)
                        .await
                    {
                        Ok(_) => (Level::Info, opened),
                        Err(err) => (Level::Error, format!("cannot open a chat: {}", err.message)),
                    },
                    Ok(Err(problem)) => (Level::Warn, problem),
                    Err(err) => (Level::Error, format!("failed: {err}")),
                };
            show(&host, true, level, message).await;
        });
    }
}
