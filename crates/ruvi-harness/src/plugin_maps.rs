//! The maps that the plugin opens, and what the user does on their cards.

use std::path::Path;

use ruvi_plugin_sdk::protocol::{Level, methods};
use serde_json::{Value, json};

use super::{Plugin, go_to, show};
use crate::agents_map::{Chosen, OnMap};
use crate::areas_share::Offer;
use crate::home::About;
use crate::roadmap_import::Source;
use crate::roadmap_keep::{FreeTask, Picked, Work};
use crate::{areas_state, code_map_screen};

impl Plugin {
    /// Opens the project's tab, or goes to the open one.
    pub(in crate::plugin) fn open_project_map(&self) {
        let Some(session) = self.session.clone().filter(|_| self.needs_ui("project")) else {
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
    pub(in crate::plugin) fn open_teams(&self, from_map: bool) {
        let Some(source) = self.teams_source() else {
            return;
        };
        let (screen, host) = (self.teams.clone(), self.host.clone());
        tokio::spawn(async move { screen.open(&host, source, from_map).await });
    }

    /// Opens them to answer what another project offers to share.
    pub(in crate::plugin) fn answer_offer(&self, offer: Offer) {
        let Some(source) = self.teams_source() else {
            return;
        };
        let (screen, host) = (self.teams.clone(), self.host.clone());
        tokio::spawn(async move { screen.share(&host, source, offer).await });
    }

    fn teams_source(&self) -> Option<areas_state::Source> {
        let (root, session) = self.project().filter(|_| self.needs_ui("teams"))?;
        Some(areas_state::Source {
            root,
            socket: session.socket(),
            keys: session.config.keys.teams.clone(),
            others: session.place().others,
        })
    }

    /// Opens the map of the project's code, or goes to the open one.
    pub(in crate::plugin) fn open_code_map(&self) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("code-map")) else {
            return;
        };
        let source = code_map_screen::Source {
            root,
            socket: session.socket(),
            keys: session.config.keys.clone(),
        };
        let (screen, host) = (self.code_map.clone(), self.host.clone());
        tokio::spawn(async move { screen.open(&host, source).await });
    }

    /// Takes a `ui/flow/action`, of a map or of a review's.
    pub(in crate::plugin) fn flow_action(&self, params: &Value) {
        if self.teams.action(&self.host, params) || self.code_map.action(&self.host, params) {
            return;
        }
        match self.map.action(params) {
            None => self.chats.flow_action(&self.host, params),
            Some(Chosen::New) => self.open_home(About::Agent, false),
            Some(Chosen::Teams) => self.open_teams(true),
            Some(Chosen::Import) => self.copy_tasks(),
            Some(Chosen::Read(text)) => self.tell_user(Level::Info, &text),
            Some(Chosen::Waits(scope, name)) => self.show_waits(scope, name),
            Some(Chosen::File(file)) => self.open_file(&file),
            Some(Chosen::Keep(work, free)) => self.keep_in_plan(work, free),
            Some(Chosen::Agent(agent)) => self.open_agent(agent),
            Some(Chosen::Elsewhere(it)) => self.tell_user(Level::Info, &it.to_string()),
            Some(Chosen::Model(card)) => self.show_card_models(card),
            Some(Chosen::Limit(agent)) => self.show_limits(Some(agent)),
            Some(Chosen::Team(about, wish)) => self.team_action(*about, wish),
            Some(Chosen::Nothing) => {}
        }
    }

    /// Copies the tasks of `TASKS.md` to the plan, once the user says yes.
    fn copy_tasks(&self) {
        let Some((root, session)) = self.project() else {
            return;
        };
        let socket = session.socket();
        let host = self.host.clone();
        tokio::spawn(async move {
            let (level, said) = match (Source { root, socket }).import(&host).await {
                Ok(None) => return,
                Ok(Some(said)) => (Level::Info, said),
                Err(problem) => problem,
            };
            show(&host, true, level, said).await;
        });
    }

    /// Opens a file of the project in a tab.
    fn open_file(&self, file: &Path) {
        let (host, open) = (self.host.clone(), json!({ "path": file, "target": "tab" }));
        tokio::spawn(async move {
            let opened = host.request::<_, Value>(methods::EDITOR_OPEN, &open);
            if let Err(err) = opened.await {
                let problem = format!("cannot open the decision: {}", err.message);
                show(&host, true, Level::Warn, problem).await;
            }
        });
    }

    /// Opens the window that puts the work of a card in the plan.
    fn keep_in_plan(&self, work: Work, free: Vec<FreeTask>) {
        let (view, host) = (self.windows.keep.clone(), self.host.clone());
        tokio::spawn(async move { view.show(&host, work, free).await });
    }

    /// Saves what the user picked there.
    pub(in crate::plugin) fn save_in_plan(&self, picked: Picked) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let (socket, host) = (session.socket(), self.host.clone());
        tokio::spawn(async move {
            if let Err(problem) = picked.save(&socket).await {
                show(&host, true, Level::Warn, problem).await;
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

    /// Takes a `ui/flow/closed`, of whichever map it was.
    pub(in crate::plugin) fn flow_closed(&self, params: &Value) {
        self.map.closed(params);
        if self.teams.flow_closed(params) {
            let (map, host) = (self.map.clone(), self.host.clone());
            tokio::spawn(async move { map.focus(&host).await });
        }
        self.code_map.flow_closed(&self.host, params);
        self.chats.flow_closed(params);
    }
}
