//! What an agent of `agent/list` says on its card (harness decision `0023`),
//! and what every card of the project's tab is made of.
//!
//! Every word and count comes from the daemon's `agent/list` and from what
//! waits for the user in this Ruvi; nothing is guessed.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::chat_opened::OpenedAgent;
use crate::chat_output::{ChatOut, tool};
use crate::other_ruvis_join::{Elsewhere, Others};
use crate::other_ruvis_said;
use crate::outcome::Agent;
use crate::roadmap_cards::Plan;
use crate::roadmap_keep::Keeps;
use crate::team_list::{OnTeam, Teams};
use crate::team_map::{self, Scene};
use crate::team_map_cards;
use crate::waits_on_map::Scopes;

/// What the cards send for `<CR>` on an agent, and for a new one.
pub const OPEN: &str = "open";
pub const NEW: &str = "new";
/// What `<CR>` does on an agent of another Ruvi.
pub const WHERE: &str = "where it is";
/// The second line of an agent that got no message yet.
const NO_MESSAGE: &str = "No message yet";
/// What a card with an agent sends to change its model.
pub const MODEL: &str = "model";
/// The action of a card that changes the spending limits of its agent.
pub const LIMIT: &str = "limit";
/// The longest text of a card: Ruvi refuses more (`:help plugin-api`).
pub const MAX_TEXT: usize = 80;
/// The longest text in the menu of a card.
pub const MAX_MENU_TEXT: usize = 48;
/// Between the counts of the first line.
pub const SEPARATOR: &str = " · ";

/// Styles of Ruvi's `ui/flow`.
pub const DEFAULT: &str = "default";
pub const MUTED: &str = "muted";
pub const INFO: &str = "info";
pub const WARN: &str = "warn";
pub const OK: &str = "ok";

/// What an agent does, as `agent/list` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Idle,
    Working,
    Waiting,
}

impl State {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Waiting => "waiting",
        }
    }

    pub const fn style(self) -> &'static str {
        match self {
            Self::Idle => OK,
            Self::Working => INFO,
            Self::Waiting => WARN,
        }
    }
}

/// One agent of `agent/list`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnMap {
    pub id: String,
    pub repo_root: PathBuf,
    pub worktree: PathBuf,
    /// The agent of the config it runs; empty from an older daemon.
    #[serde(default)]
    backend: String,
    /// `None` for the one the agent uses by itself.
    #[serde(default)]
    model: Option<String>,
    state: State,
    task: Option<String>,
    now: Option<String>,
    /// The id of the task of the project's plan that it does.
    #[serde(default)]
    pub plan_task: Option<String>,
}

impl OnMap {
    /// Whether it runs a turn, also one that waits for the user.
    pub fn is_in_turn(&self) -> bool {
        self.state != State::Idle
    }

    /// The id of its card. A worktree belongs to one agent, whatever its id.
    pub fn card_id(&self) -> String {
        card_id("a", &self.worktree)
    }

    /// What the other Ruvis are told about it, besides its goal and team.
    pub fn said(&self) -> other_ruvis_said::Agent {
        other_ruvis_said::Agent {
            id: self.id.clone(),
            state: self.state,
            task: self.task.clone(),
            now: self.shown_now(),
            goal: None,
            team: None,
        }
    }

    /// What it does now, with paths from its worktree.
    fn shown_now(&self) -> Option<String> {
        let worktree = format!("{}/", self.worktree.display());
        self.now.as_deref().map(|now| match tool(now, &worktree) {
            ChatOut::Tool { text, .. } => text,
            ChatOut::Block(..)
            | ChatOut::About { .. }
            | ChatOut::Stream(_)
            | ChatOut::Opened { .. } => String::new(),
        })
    }

    /// The first message to it.
    pub fn does(&self) -> Option<&str> {
        self.task.as_deref()
    }

    /// Whether no turn of it runs.
    pub fn is_idle(&self) -> bool {
        self.state == State::Idle
    }

    /// Whether it waits for the user.
    pub fn waits(&self) -> bool {
        self.state == State::Waiting
    }
}

/// An answer of `agent/list`, and its number, to wait for the next one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub agents: Vec<OnMap>,
    pub seen: u64,
    /// How many times the daemon changed the plan of its project.
    #[serde(default)]
    pub plan_changes: u64,
    #[serde(flatten)]
    pub teams: Teams,
    /// The agents that the chats of projects opened.
    #[serde(default)]
    pub opened: Vec<OpenedAgent>,
    /// The projects whose chat answered although the user wrote nothing.
    #[serde(default)]
    pub woken: Vec<PathBuf>,
    /// What the other Ruvis say of their projects.
    #[serde(skip)]
    pub elsewhere: Others,
}

/// A map, ready to send.
#[derive(Default)]
pub struct Cards {
    pub nodes: Vec<Value>,
    pub edges: Vec<Value>,
    pub summary: Vec<Value>,
    /// The card to start on: the first agent that waits for the user.
    pub first: Option<String>,
    /// The agent of each card.
    pub agents: HashMap<String, OnMap>,
    /// The folder of each project of another Ruvi.
    pub elsewhere: HashMap<PathBuf, String>,
    /// What each other card of those projects is about.
    pub there: HashMap<String, Elsewhere>,
    /// The folders of the projects, in order, when there are several.
    pub map_folders: Vec<String>,
    /// The goal or the task of each card of a team.
    pub teams: HashMap<String, OnTeam>,
    /// All the text of each task of the plan, by its card.
    pub tasks: HashMap<String, String>,
    /// What each task of a goal does, by the goal's card.
    pub steps: HashMap<String, String>,
    /// What the cards with work can be in the plan.
    pub keeps: Keeps,
    /// The cards that are folders of the timeline, in order.
    pub folders: Vec<String>,
    /// The file of the decision of each card that is one.
    pub decisions: HashMap<String, PathBuf>,
    /// What waits is shown for these cards.
    pub scopes: Scopes,
}

pub fn span(text: &str, style: &str) -> Value {
    json!({ "text": cut_chars(text, MAX_TEXT), "style": style })
}

/// The id of the card of `path`: the same each time the map is sent, and
/// short, since Ruvi refuses long ones.
pub fn card_id(kind: &str, path: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    format!("{kind}{:016x}", hasher.finish())
}

/// `1 agent`, `2 agents`.
pub fn count(number: usize, name: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {name}{plural}")
}

/// `key` as the key of a card, when Ruvi can take it: a letter or digit.
pub fn card_key(key: &str) -> Option<char> {
    let mut chars = key.chars();
    let one = chars.next().filter(|_| chars.next().is_none());
    one.filter(char::is_ascii_alphanumeric)
}

/// The cards of `running` and of the tasks in the `plan` of `own`, this Ruvi's
/// project, which shows even without agents. `needs` says what agents need from
/// the user in this Ruvi. A key of `keys` works when Ruvi can take it as a
/// card's key.
pub fn cards(
    running: &Running,
    plan: &Plan,
    needs: &HashMap<Agent, String>,
    own: Option<&Path>,
    keys: &KeysConfig,
) -> Cards {
    let mut agents = running.agents.clone();
    for agent in &mut agents {
        // Only the daemon knows about a question; only this Ruvi, the rest.
        let owed = needs.get(&(agent.repo_root.clone(), agent.id.clone()));
        if let Some(owed) = owed.filter(|_| agent.state != State::Waiting) {
            agent.state = State::Waiting;
            agent.now = Some(owed.clone());
        }
    }
    let new = team_map_cards::action(NEW, "new agent", &keys.new_agent);
    let scene = Scene {
        agents: &agents,
        teams: &running.teams,
        plan,
        others: &running.elsewhere,
        needs,
        own,
        keys,
        new: &new,
    };
    team_map::cards(&scene)
}

/// The name of the directory of a project.
pub fn project_name(root: &Path) -> String {
    root.file_name().map_or_else(
        || "no project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// What an agent does now, or needs from the user.
pub fn doing(agent: &OnMap) -> Value {
    let now = agent.shown_now();
    doing_now(agent.state, now.as_deref(), agent.task.is_some())
}

/// The same for one in `state` that says what it does `now`. One without a
/// message has done nothing.
pub fn doing_now(state: State, now: Option<&str>, has_message: bool) -> Value {
    match (state, now) {
        (State::Waiting, now) => span(&format!("Needs you: {}", now.unwrap_or_default()), WARN),
        (State::Working, Some(now)) => span(&format!("Now: {now}"), MUTED),
        (State::Working, None) => span("Turn started", MUTED),
        (State::Idle, _) if has_message => span("Turn ended", MUTED),
        (State::Idle, _) => span("", MUTED),
    }
}

/// The line of a card's menu that changes the model of `agent`, naming the
/// one it has. None for a daemon that doesn't say what it runs.
pub fn model_action(agent: &OnMap, keys: &KeysConfig) -> Option<Value> {
    if agent.backend.is_empty() {
        return None;
    }
    let now = agent.model.as_ref().unwrap_or(&agent.backend);
    let label = cut_chars(&format!("Change its model  {now}"), MAX_MENU_TEXT);
    Some(team_map_cards::action(MODEL, &label, &keys.map_model))
}

/// The lines of a card's menu that change `agent`: its model and its
/// spending limits.
pub fn agent_actions(agent: &OnMap, keys: &KeysConfig) -> impl Iterator<Item = Value> {
    let limit = team_map_cards::action(LIMIT, "Change its limit", &keys.map_limit);
    model_action(agent, keys).into_iter().chain([limit])
}

/// The card of `agent`, which has the name of what it does: `name`, the one of
/// its task in the plan, else the first message to it.
pub fn agent_card(
    id: &str,
    agent: &OnMap,
    name: Option<&str>,
    new: Option<&Value>,
    keys: &KeysConfig,
) -> Value {
    let does = name.or(agent.task.as_deref());
    let who = if does.is_some() {
        &agent.id
    } else {
        NO_MESSAGE
    };
    let style = agent.state.style();
    let mut actions = vec![json!({ "id": OPEN, "label": "open" })];
    actions.extend(new.cloned());
    actions.extend(agent_actions(agent, keys));
    json!({
        "id": id,
        "title": cut_chars(does.unwrap_or(&agent.id), MAX_TEXT),
        "actions": actions,
        "card": {
            "label": "",
            "border": "none",
            "style": style,
            "status": span(agent.state.name(), style),
            "waits": agent.waits(),
            "lines": [[span(who, MUTED)], [doing(agent)]],
        },
    })
}

#[cfg(test)]
#[path = "agents_map_cards_tests.rs"]
mod tests;
