//! The tabs and windows the plugin opens: the home, chats and the list of
//! worktrees.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Plugin, Session, show};
use crate::agents_map::{Chosen, OnMap};
use crate::chat;
use crate::home;
use crate::protocol::{Level, PERMISSION_DENIED, methods};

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

    /// Takes a `home/action`.
    pub(super) fn home_action(&self, params: Value) {
        match self.home.action(params).as_deref() {
            Some(home::MAP) => self.open_map(),
            Some(home::WORKTREES) => self.list_worktrees(),
            _ => {}
        }
    }

    /// Opens the map of agents, or goes to the open one.
    pub(super) fn open_map(&self) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("map")) else {
            return;
        };
        let (map, host, chats) = (self.map.clone(), self.host.clone(), self.chats.clone());
        let new_agent = session.config.keys.new_agent.clone();
        tokio::spawn(async move {
            if let Err((level, problem)) = map.open(&host, chats, session.place(), &new_agent).await
            {
                show(&host, true, level, problem).await;
            }
        });
    }

    /// Takes a `ui/flow/action`, of the map of agents or of a review's.
    pub(super) fn flow_action(&self, params: &Value) {
        match self.map.action(params) {
            None => self.chats.flow_action(&self.host, params),
            Some(Chosen::New) => self.open_home(false),
            Some(Chosen::Agent(agent)) => self.open_agent(agent),
            Some(Chosen::Nothing) => {}
        }
    }

    /// Goes to the chat with an agent of the map, or opens one.
    fn open_agent(&self, agent: OnMap) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let socket = session.socket();
        let Some(tab) = self.chats.tab_of(&agent.worktree) else {
            return self.chat(agent.id, agent.repo_root, socket);
        };
        let host = self.host.clone();
        tokio::spawn(async move {
            let focus = json!({ "tab": tab });
            let went = host.request::<_, Value>(methods::TAB_FOCUS, &focus);
            if let Err(err) = went.await {
                let message = format!("cannot go to the chat: {}", err.message);
                show(&host, true, Level::Error, message).await;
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
