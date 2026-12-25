//! The tabs and windows the plugin opens: the home, chats and the lists of
//! worktrees and saved chats.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Plugin, Session, show};
use crate::agents_map::{Chosen, OnMap};
use crate::chat::{self, Target};
use crate::chat_feed::Feed;
use crate::chat_history::{GoesOn, go_on};
use crate::chat_output;
use crate::chats_view::Source;
use crate::commands::Subcommand;
use crate::home;
use crate::host::Host;
use crate::protocol::{Level, PERMISSION_DENIED, methods};

/// Told, after the agent's id, when its chat goes on.
const GOES_ON: &str = "goes on where it stopped";
/// Shown in a chat whose worktree was gone. The agent hears it too.
const REMADE: &str =
    "this chat's worktree was gone, so the agent goes on in a new one; files may differ";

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
            Some(home::CHATS) => self.list_chats(),
            _ => {}
        }
    }

    /// Takes a `ui/input/key`, of the home's box or a chat's.
    pub(super) fn input_key(&self, params: Value) {
        if self.home.asks_chats(&params) {
            self.list_chats();
        } else if !self.home.key(&params) {
            self.chats.key(&self.host, params);
        }
    }

    /// Takes a `ui/key`, of one of the lists.
    pub(super) fn view_key(&self, params: Value) {
        if let Some(id) = self.saved.key(&self.host, &params) {
            self.open_saved(id);
        } else if let Some(id) = self.worktrees.key(&self.host, params) {
            self.run_command(Subcommand::Open(id));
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
        let Some(chat) = self.chats.with(&agent.worktree) else {
            return self.chat(agent.id, agent.repo_root, socket);
        };
        let host = self.host.clone();
        tokio::spawn(async move { go_to(&host, &chat).await });
    }

    /// Lists the project's saved chats in a window.
    pub(super) fn list_chats(&self) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("chats")) else {
            return;
        };
        let source = Source {
            root,
            socket: session.socket(),
            delete_key: session.config.keys.delete_chat.clone(),
        };
        let (view, host) = (self.saved.clone(), self.host.clone());
        tokio::spawn(async move { view.show(&host, source).await });
    }

    /// Goes on with saved chat `id`: starts its agent again unless it runs,
    /// and goes to its tab or opens one.
    fn open_saved(&self, id: String) {
        let Some((project_root, session)) = self.project() else {
            return;
        };
        let target = Target {
            id,
            project_root,
            socket: session.socket(),
        };
        let mut start = self.chat_start();
        let (host, chats) = (self.host.clone(), self.chats.clone());
        tokio::spawn(async move {
            let id = target.id.clone();
            let mut started = false;
            let agent = if let Ok(worktree) = look(&target, chat::locate).await {
                let remade = false;
                Ok(GoesOn { worktree, remade })
            } else {
                started = true;
                show(&host, true, Level::Info, format!("{id}: starting again…")).await;
                look(&target, go_on).await
            };
            let agent = match agent {
                Ok(agent) => agent,
                Err(problem) => {
                    let message = format!("{id} did not start: {problem}");
                    return show(&host, true, Level::Error, message).await;
                }
            };
            let notice = agent.remade.then(|| chat_output::note("worktree", REMADE));
            if let Some(chat) = chats.with(&agent.worktree) {
                if let Some(notice) = notice {
                    chat.show(notice);
                }
                go_to(&host, &chat).await;
            } else {
                start.notice = notice;
                let opened = chat::open(&host, &chats, target, agent.worktree, start);
                if let Err(err) = opened.await {
                    let message = format!("cannot open the chat: {}", err.message);
                    return show(&host, true, Level::Error, message).await;
                }
            }
            if started {
                show(&host, true, Level::Info, format!("{id}: {GOES_ON}")).await;
            }
        });
    }

    /// How a chat starts, but for what the home chose.
    fn chat_start(&self) -> chat::Start {
        let keys = self.session.as_ref().map(|s| s.config.keys.clone());
        chat::Start {
            mode_key: keys.unwrap_or_default().switch_mode,
            ..chat::Start::default()
        }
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
        let start = self.chat_start();
        let (host, chats) = (self.host.clone(), self.chats.clone());
        let target = Target {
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

/// Goes to the tab of `chat`.
async fn go_to(host: &Host, chat: &Feed) {
    let focus = json!({ "tab": chat.tab() });
    let went = host.request::<_, Value>(methods::TAB_FOCUS, &focus);
    if let Err(err) = went.await {
        let message = format!("cannot go to the chat: {}", err.message);
        show(host, true, Level::Error, message).await;
    }
}

/// Asks the daemon about `target` with `ask`, off the message loop.
async fn look<T: Send + 'static>(
    target: &Target,
    ask: fn(&Target) -> Result<T, String>,
) -> Result<T, String> {
    let target = target.clone();
    let asked = tokio::task::spawn_blocking(move || ask(&target));
    asked.await.unwrap_or_else(|err| Err(err.to_string()))
}

#[cfg(test)]
#[path = "plugin_tabs_tests.rs"]
mod tests;
