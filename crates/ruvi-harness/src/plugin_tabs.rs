//! The tabs and windows the plugin opens: the home, chats and the lists of
//! worktrees and saved chats.

use crate::daemon::Daemon;
use std::path::PathBuf;

use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_plugin_sdk::protocol::{Level, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use super::{Plugin, Session, show};
use crate::agents_map::{Chosen, OnMap, OnModel};
use crate::areas_state;
use crate::chat::{self, Chats, Target};
use crate::chat_feed::Feed;
use crate::chat_history::{find, place};
use crate::chats_view::Source;
use crate::commands::Subcommand;
use crate::commands_view::{COMMANDS, CommandsView};
use crate::home::{self, About};
use crate::home_sign_ins::SIGN_INS;
use crate::limits_view::{Agent, LimitsView};
use crate::models_rows::Choice;
use crate::models_view::{Asked, For, ModelsView, Who, ask};
use crate::notices_view::{NOTICES, NoticesView};
use crate::team_waits::TeamWaits;

/// The windows that change what the harness remembers.
#[derive(Default)]
pub(super) struct Windows {
    pub(super) models: ModelsView,
    limits: LimitsView,
    notices: NoticesView,
    pub(super) commands: CommandsView,
}

impl Plugin {
    /// Takes a `ui/input/submit`, from the home's box or a chat's.
    pub(super) fn submit(&self, params: Value) {
        let place = self.session.as_ref().map(Session::place);
        let taken = place.is_some_and(|p| self.home.submit(&self.host, &self.chats, &p, &params));
        if !taken {
            self.chats.submit(&self.host, params);
        }
    }

    /// Takes a `home/action`.
    pub(super) fn home_action(&self, params: Value) {
        match self.home.action(params).as_deref() {
            Some(home::NEW_AGENT) => self.open_home(About::Agent, false),
            Some(home::MAP) => self.open_map(),
            Some(home::WORKTREES) => self.list_worktrees(),
            Some(home::CHATS) => self.list_chats(),
            Some(home::MODELS) => self.show_models(None),
            Some(SIGN_INS) => self.show_sign_ins(None),
            Some(home::LIMITS) => self.show_limits(None),
            Some(COMMANDS) => self.show_commands(),
            Some(NOTICES) => self.show_notices(),
            _ => {}
        }
    }

    /// Takes a `ui/input/key`, of the home's box or a chat's.
    pub(super) fn input_key(&self, params: Value) {
        if self.home.asks_chats(&params) {
            self.list_chats();
        } else if self.chats.asks_project_ai(&params) {
            self.show_project_models();
        } else if let Some(chat) = self.chats.asks_ai(&params) {
            self.show_models(Some(chat));
        } else if let Some(agent) = self.chats.asks_limits(&params) {
            // The project's chat has no limit of its own.
            self.show_limits(Some(agent).filter(|agent| agent.id != PROJECT_CHAT));
        } else if !self.home.key(&params) {
            self.chats.key(&self.host, params);
        }
    }

    /// Takes a `ui/closed`, of whichever list or window it was.
    pub(super) fn view_closed(&self, params: Value) {
        self.map.plans.closed(&params);
        self.chats.access.closed(&params);
        self.saved.closed(&params);
        self.home.sign_ins.closed(&params);
        self.windows.models.closed(&params);
        self.windows.limits.closed(&params);
        self.windows.notices.closed(&params);
        self.commands_closed(&params);
        self.teams.view_closed(&params);
        self.worktrees.closed(params);
    }

    /// Takes a `ui/resized`: each window draws again only its own.
    pub(super) fn view_resized(&self, params: &Value) {
        self.windows.models.resized(&self.host, params);
        self.windows.limits.resized(&self.host, params);
        self.windows.notices.resized(&self.host, params);
        self.windows.commands.resized(&self.host, params);
        self.saved.resized(&self.host, params);
        self.home.sign_ins.resized(&self.host, params);
        self.teams.resized(&self.host, params);
    }

    /// Takes a `ui/input/closed`.
    pub(super) fn input_closed(&self, params: Value) {
        self.home.closed(&params);
        self.chats.closed(params);
    }

    /// Takes a `ui/flow/closed`, of whichever map it was.
    pub(super) fn flow_closed(&self, params: &Value) {
        self.map.closed(params);
        self.roadmap.closed(params);
        if self.teams.flow_closed(params) {
            let (map, host) = (self.map.clone(), self.host.clone());
            tokio::spawn(async move { map.focus(&host).await });
        }
        self.chats.flow_closed(params);
    }

    /// Takes a `review/resolved`.
    pub(super) fn review_resolved(&self, params: Value) {
        if let Some(agent) = self.chats.review_resolved(&self.host, params) {
            self.accepted(agent);
        }
    }

    /// Takes a `ui/key`, of one of the lists.
    pub(super) fn view_key(&self, params: Value) {
        if self.teams.key(&self.host, &params) || self.chats.access.key(&self.host, &params) {
            return;
        }
        let commands = &self.windows.commands;
        if commands.key(&self.host, &params) || self.map.plans.key(&self.host, &self.chats, &params)
        {
            return;
        }
        if let Some(asked) = self.windows.models.key(&self.host, &params) {
            self.do_asked(asked);
        } else if let Some(row) = self.home.sign_ins.key(&params) {
            if let Some(session) = self.session.as_ref() {
                let (home, host, socket) = (self.home.clone(), self.host.clone(), session.socket());
                tokio::spawn(async move { home.take_sign_in(&host, &socket, row).await });
            }
        } else if let Some(set) = self.windows.limits.key(&self.host, &params) {
            let (view, host) = (self.windows.limits.clone(), self.host.clone());
            let home = self.home.clone();
            let place = self.session.as_ref().map(super::Session::place);
            tokio::spawn(async move {
                view.set(&host, set).await;
                if let Some(place) = place {
                    home.choice_changed(place).await;
                }
            });
        } else if let Some(choice) = self.windows.notices.key(&params) {
            let (view, host) = (self.windows.notices.clone(), self.host.clone());
            let home = self.home.clone();
            let place = self.session.as_ref().map(super::Session::place);
            tokio::spawn(async move {
                view.set(&host, choice).await;
                if let (Some(tab), Some(place)) = (home.tab(), place) {
                    let _ = home.ask(tab, place).await;
                }
            });
        } else if let Some(id) = self.saved.key(&self.host, &params) {
            if let Some((root, session)) = self.project() {
                self.chat(id, root, session.socket());
            }
        } else if let Some(id) = self.worktrees.key(&self.host, params) {
            self.run_command(Subcommand::Open(id));
        }
    }

    /// Opens the window of sign-ins, optionally on `agent`.
    pub(super) fn show_sign_ins(&self, agent: Option<String>) {
        let Some(session) = self.session.as_ref().filter(|_| self.needs_ui("sign-in")) else {
            return;
        };
        let (view, host) = (self.home.sign_ins.clone(), self.host.clone());
        let socket = session.socket();
        tokio::spawn(async move { view.show(&host, socket, agent.as_deref()).await });
    }

    /// Opens the window of AI models, from the home or from a chat.
    fn show_models(&self, one: Option<For>) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("models")) else {
            return;
        };
        let (view, host) = (self.windows.models.clone(), self.host.clone());
        let (socket, keys) = (session.socket(), session.config.keys.clone());
        tokio::spawn(async move { view.show(&host, socket, keys, one).await });
    }

    /// Opens the window of spending limits, for `agent` too.
    fn show_limits(&self, agent: Option<Agent>) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("limits")) else {
            return;
        };
        let (view, host) = (self.windows.limits.clone(), self.host.clone());
        let (socket, keys) = (session.socket(), session.config.keys.clone());
        tokio::spawn(async move { view.show(&host, socket, keys, agent).await });
    }

    /// Opens the window of what the user is told of.
    fn show_notices(&self) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("home")) else {
            return;
        };
        let (view, host) = (self.windows.notices.clone(), self.host.clone());
        let tries = session.config.notify_after_tries.clone();
        tokio::spawn(async move { view.show(&host, session.socket(), tries).await });
    }

    /// Opens the window of AI models for the agent of a card.
    fn show_card_models(&self, card: OnModel) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let target = Target {
            id: card.id.clone(),
            project_root: card.root.clone(),
            socket: session.socket(),
        };
        let (view, host) = (self.windows.models.clone(), self.host.clone());
        let keys = session.config.keys.clone();
        tokio::spawn(async move {
            let now = chat::running_ai(&target).await;
            let one = For {
                who: Who::Card(card),
                now,
            };
            view.show(&host, target.socket, keys, Some(one)).await;
        });
    }

    /// Does what a key of the window of AI models asked.
    fn do_asked(&self, asked: Asked) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let (host, socket, place) = (self.host.clone(), session.socket(), session.place());
        match asked {
            Asked::Set(role, choice) => {
                let (view, home) = (self.windows.models.clone(), self.home.clone());
                let chats = self.chats.clone();
                tokio::spawn(async move {
                    view.set(&host, &socket, role, choice).await;
                    home.choice_changed(place).await;
                    chats.project_ai_changed(&host).await;
                });
            }
            Asked::Change { who, to } => {
                let chats = self.chats.clone();
                // An open chat shows what changed, also when the map asked.
                let input = match &who {
                    Who::Chat(input) => Some(*input),
                    Who::Card(card) => chats.box_of(&card.root, &card.id),
                };
                tokio::spawn(async move {
                    match (input, who) {
                        (Some(input), _) => chats.change_ai(&host, input, to).await,
                        (None, Who::Card(card)) => change_card(&host, &socket, &card, &to).await,
                        (None, Who::Chat(_)) => {}
                    }
                });
            }
        }
    }

    /// Opens the map of agents, or goes to the open one.
    pub(super) fn open_map(&self) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("map")) else {
            return;
        };
        let (map, host, chats) = (self.map.clone(), self.host.clone(), self.chats.clone());
        let keys = session.config.keys.clone();
        tokio::spawn(async move {
            if let Err((level, problem)) = map.open(&host, chats, session.place(), &keys).await {
                show(&host, true, level, problem).await;
            }
        });
    }

    /// Opens the teams of the project, to change and confirm them. Closing
    /// them goes back to the map when they were opened `from_map`.
    pub(super) fn open_teams(&self, from_map: bool) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("teams")) else {
            return;
        };
        let source = areas_state::Source {
            root,
            socket: session.socket(),
            keys: session.config.keys.teams.clone(),
        };
        let (screen, host) = (self.teams.clone(), self.host.clone());
        tokio::spawn(async move { screen.open(&host, source, from_map).await });
    }

    /// Takes a `ui/flow/action`, of a map or of a review's.
    pub(super) fn flow_action(&self, params: &Value) {
        if self.teams.action(&self.host, params) || self.roadmap.action(&self.host, params) {
            return;
        }
        match self.map.action(params) {
            None => self.chats.flow_action(&self.host, params),
            Some(Chosen::New) => self.open_home(About::Agent, false),
            Some(Chosen::Teams) => self.open_teams(true),
            Some(Chosen::Tidy) => self.tidy_map(false),
            Some(Chosen::Untidy) => self.tidy_map(true),
            Some(Chosen::Agent(agent)) => self.open_agent(agent),
            Some(Chosen::Elsewhere(it)) => self.tell_user(Level::Info, &it.to_string()),
            Some(Chosen::Model(card)) => self.show_card_models(card),
            Some(Chosen::Limit(agent)) => self.show_limits(Some(agent)),
            Some(Chosen::Team(about, wish)) => self.team_action(*about, wish),
            Some(Chosen::Nothing) => {}
        }
    }

    /// Tidies the map, or puts it back.
    fn tidy_map(&self, back: bool) {
        let (map, host) = (self.map.clone(), self.host.clone());
        tokio::spawn(async move {
            if back {
                map.untidy(&host).await;
            } else {
                map.tidy(&host).await;
            }
        });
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
        tokio::spawn(async move { go_to(&host, &chat, None).await });
    }

    /// Lists the project's saved chats in a window.
    pub(super) fn list_chats(&self) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("chat")) else {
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

    /// Goes to the chat with agent `id`, or opens it in a tab, off the
    /// message loop. An agent that ended starts again.
    pub(super) fn chat(&self, id: String, project_root: PathBuf, socket: Daemon) {
        if !self.needs_ui("chat") {
            return;
        }
        let target = Target {
            id,
            project_root,
            socket,
        };
        let (host, chats) = (self.host.clone(), self.chats.clone());
        tokio::spawn(open_chat(host, chats, target, self.chat_start()));
    }

    /// How a chat starts, but for what the home chose.
    pub(super) fn chat_start(&self) -> chat::Start {
        let keys = self.session.as_ref().map(|s| s.config.keys.clone());
        let keys = keys.unwrap_or_default();
        chat::Start {
            keys,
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
}

/// Goes to the chat with `target`, or opens it in a tab. An agent that ended
/// starts again only with a message of the user.
pub(super) async fn open_chat(host: Host, chats: Chats, target: Target, mut start: chat::Start) {
    // The agent of the project's chat only runs while it answers.
    let running = if target.is_project() {
        Ok(None)
    } else {
        look(&target, find).await
    };
    let running = match running {
        Ok(running) => running,
        Err(problem) => return show(&host, true, Level::Warn, problem).await,
    };
    start.asleep = true;
    let place = match running {
        Some(worktree) => Ok(worktree),
        None => look(&target, place).await,
    };
    let place = match place {
        Ok(place) => place,
        Err(problem) => return show(&host, true, Level::Warn, problem).await,
    };
    if let Some(chat) = chats.with(&place) {
        chats.review_again(&host, &target);
        return go_to(&host, &chat, None).await;
    }
    start.goes_on = true;
    let opened = chat::open(&host, &chats, target, place, start);
    if let Err(err) = opened.await {
        let message = format!("cannot open the chat: {}", err.message);
        show(&host, true, Level::Error, message).await;
    }
}

/// Opens the chat with `target` as it is, or goes to it: its agent closed,
/// and only a message of the user starts it again. Selects the question
/// about the call with `hash`.
pub(super) async fn open_asking(
    host: Host,
    (chats, waits): (Chats, TeamWaits),
    target: Target,
    mut start: chat::Start,
    hash: &str,
) {
    if chats.asking(&target, hash).is_none() {
        let worktree = match look(&target, place).await {
            Ok(worktree) => worktree,
            Err(problem) => return show(&host, true, Level::Warn, problem).await,
        };
        start.asleep = true;
        let opened = chat::open(&host, &chats, target.clone(), worktree, start);
        if let Err(err) = opened.await {
            let message = format!("cannot open the chat: {}", err.message);
            return show(&host, true, Level::Error, message).await;
        }
    }
    waits.refresh(&host, &chats, &target.socket).await;
    let Some((chat, block)) = chats.asking(&target, hash) else {
        return;
    };
    let feed = chat.clone();
    let _ = tokio::task::spawn_blocking(move || feed.wait_shown()).await;
    go_to(&host, &chat, block).await;
}

/// Changes the model of an agent with no open chat, and says so.
async fn change_card(host: &Host, socket: &Daemon, card: &OnModel, to: &Choice) {
    let params = json!({
        "repoPath": card.root,
        "id": card.id,
        "agent": to.agent,
        "model": to.model,
    });
    match ask(socket, "agent/model", params).await {
        Ok(_) => {
            let message = format!("{}: {} from its next turn", card.id, to.name());
            show(host, true, Level::Info, message).await;
        }
        Err(problem) => show(host, true, Level::Warn, problem).await,
    }
}

/// Goes to the tab of `chat`, and to a block of it.
async fn go_to(host: &Host, chat: &Feed, block: Option<u64>) {
    let mut focus = json!({ "tab": chat.tab() });
    if let Some(block) = block {
        focus["block"] = json!(block);
    }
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
