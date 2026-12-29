//! What the map of agents shows: a card for each project, with its running
//! agents around it (harness decision `0023`).
//!
//! Every word and count comes from the daemon's `agent/list` and from what
//! waits for the user in this Ruvi; nothing is guessed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::chat_opened::OpenedAgent;
use crate::chat_output::{ChatOut, tool};
use crate::other_ruvis_said;
use crate::outcome::Agent;
use crate::team_list::{OnTeam, Teams};
use crate::team_map::{self, Born, Scene};
use crate::team_map_cards;
use crate::team_places::Places;
use crate::team_tidy::Tidy;

/// What the cards send for `<CR>` on an agent, and for a new one.
pub const OPEN: &str = "open";
pub const NEW: &str = "new";
/// What `<CR>` does on an agent of another Ruvi.
const WHERE: &str = "where it is";
/// What a card with an agent sends to change its model.
pub const MODEL: &str = "model";
/// The action of a card that changes the spending limits of its agent.
pub const LIMIT: &str = "limit";
/// Most cards in one map, and the longest text of one: Ruvi refuses more
/// (`:help plugin-api`).
const MAX_CARDS: usize = 64;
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
    const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Waiting => "waiting",
        }
    }

    const fn style(self) -> &'static str {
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
    /// It is in the project of another Ruvi, where everything about it
    /// happens.
    #[serde(skip)]
    pub elsewhere: bool,
}

impl OnMap {
    /// Whether it runs a turn, also one that waits for the user.
    pub fn is_in_turn(&self) -> bool {
        self.state != State::Idle
    }

    /// An agent that another Ruvi has in its `project`.
    pub fn elsewhere(project: &Path, agent: other_ruvis_said::Agent) -> Self {
        Self {
            id: agent.id,
            repo_root: project.to_owned(),
            // Its own Ruvi knows that.
            worktree: PathBuf::new(),
            backend: String::new(),
            model: None,
            state: agent.state,
            task: agent.task,
            now: agent.now,
            elsewhere: true,
        }
    }

    /// The id of its card. A worktree belongs to one agent, whatever its id.
    pub fn card_id(&self) -> String {
        if self.elsewhere {
            // Such an id is one plain name, so no two are the same path.
            card_id("e", &self.repo_root.join(&self.id))
        } else {
            card_id("a", &self.worktree)
        }
    }

    /// What the other Ruvis are told about it.
    pub fn said(&self) -> other_ruvis_said::Agent {
        other_ruvis_said::Agent {
            id: self.id.clone(),
            state: self.state,
            task: self.task.clone(),
            now: self.shown_now(),
        }
    }

    /// What it does now, with paths from its worktree.
    fn shown_now(&self) -> Option<String> {
        let worktree = format!("{}/", self.worktree.display());
        self.now.as_deref().map(|now| match tool(now, &worktree) {
            ChatOut::Tool { text, .. } => text,
            ChatOut::Block(..) | ChatOut::Stream(_) | ChatOut::Opened { .. } => String::new(),
        })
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
pub struct Running {
    pub agents: Vec<OnMap>,
    pub seen: u64,
    #[serde(flatten)]
    pub teams: Teams,
    /// The agents that the chats of projects opened.
    #[serde(default)]
    pub opened: Vec<OpenedAgent>,
    /// The projects of the other Ruvis, also those without agents.
    #[serde(skip)]
    pub elsewhere: BTreeSet<PathBuf>,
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
    /// The card of each project of another Ruvi.
    pub elsewhere: HashMap<PathBuf, String>,
    /// The goal or the task of each card of a team.
    pub teams: HashMap<String, OnTeam>,
    /// Every card says its map and its place, so changes go one by one.
    pub placed: bool,
    /// Places picked for new cards, for the daemon to keep.
    pub born: Vec<Born>,
    /// The project's map, to tidy it.
    pub tidy: Option<Tidy>,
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

/// How many agents are in each state.
#[derive(Clone, Copy, Default)]
struct Counts {
    all: usize,
    working: usize,
    waiting: usize,
    idle: usize,
}

impl Counts {
    fn of<'a>(agents: impl IntoIterator<Item = &'a OnMap>) -> Self {
        let mut counts = Self::default();
        for agent in agents {
            counts.all += 1;
            *match agent.state {
                State::Working => &mut counts.working,
                State::Waiting => &mut counts.waiting,
                State::Idle => &mut counts.idle,
            } += 1;
        }
        counts
    }

    /// The counts above zero, each in its color.
    fn spans(self) -> Vec<Value> {
        let states = [
            (self.working, "working", INFO),
            (self.waiting, "waiting for you", WARN),
            (self.idle, "idle", OK),
        ];
        let some = states.into_iter().filter(|(number, ..)| *number > 0);
        some.map(|(number, name, style)| span(&format!("{number} {name}"), style))
            .collect()
    }

    /// The last line of a project: who waits, or what they all do.
    fn line(self) -> Value {
        if self.waiting > 0 {
            span(&format!("{} waiting for you", self.waiting), WARN)
        } else if self.idle > 0 {
            span(&format!("{} idle", self.idle), OK)
        } else {
            span("all working", INFO)
        }
    }
}

/// The map of `running`. `needs` says what agents need from the user in this
/// Ruvi, and `own` is its project, which shows even without agents. A key of
/// `keys` works when Ruvi can take it as a card's key. With teams or goals it
/// is the map of teams, whose cards stay in their `places`.
pub fn cards(
    running: &Running,
    needs: &HashMap<Agent, String>,
    own: Option<&Path>,
    keys: &KeysConfig,
    places: &mut Places,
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
    let teams = &running.teams;
    if !(teams.goals.is_empty() && teams.areas.is_empty()) {
        let scene = Scene {
            agents: &agents,
            teams,
            elsewhere: &running.elsewhere,
            needs,
            own,
            keys,
            new: &new,
        };
        return team_map::cards(&scene, places);
    }
    let mut projects: BTreeMap<&Path, Vec<&OnMap>> = BTreeMap::new();
    for agent in &agents {
        projects.entry(&agent.repo_root).or_default().push(agent);
    }
    for root in &running.elsewhere {
        projects.entry(root).or_default();
    }
    // The open project is there also before it has an agent.
    if let Some(own) = own.filter(|_| !running.elsewhere.is_empty()) {
        projects.entry(own).or_default();
    }
    if projects.is_empty() {
        projects.insert(own.unwrap_or(Path::new("")), Vec::new());
    }
    let mut map = Cards {
        nodes: Vec::new(),
        edges: Vec::new(),
        summary: summary(projects.len(), Counts::of(&agents)),
        first: None,
        agents: HashMap::new(),
        elsewhere: HashMap::new(),
        teams: HashMap::new(),
        placed: false,
        born: Vec::new(),
        tidy: None,
    };
    let mut left_out = 0;
    // This Ruvi's own project first.
    let (mine, others): (Vec<_>, Vec<_>) = projects.iter().partition(|(p, _)| Some(**p) == own);
    for (root, agents) in mine.into_iter().chain(others) {
        if map.nodes.len() == MAX_CARDS {
            left_out += agents.len();
            continue;
        }
        let project = card_id("p", root);
        // An agent starts only in the project of this Ruvi.
        let new = (!running.elsewhere.contains(*root)).then_some(&new);
        map.nodes.push(project_card(&project, root, agents, new));
        if new.is_none() {
            map.elsewhere.insert(root.to_path_buf(), project.clone());
        }
        for agent in agents {
            if map.nodes.len() == MAX_CARDS {
                left_out += 1;
                continue;
            }
            let id = agent.card_id();
            // Ruvi refuses a map with a card that is there twice.
            if map.agents.contains_key(&id) {
                left_out += 1;
                continue;
            }
            map.nodes.push(agent_card(&id, agent, new, keys));
            // A Ruvi without this layout doesn't know this style and refuses
            // the map, instead of showing it as a review's.
            map.edges
                .push(json!({ "from": project, "to": id, "style": MUTED }));
            if agent.state == State::Waiting && map.first.is_none() {
                map.first = Some(id.clone());
            }
            map.agents.insert(id, (*agent).clone());
        }
    }
    if left_out > 0 {
        map.summary.push(span(SEPARATOR, MUTED));
        map.summary
            .push(span(&format!("{left_out} not shown"), WARN));
    }
    map
}

fn summary(projects: usize, counts: Counts) -> Vec<Value> {
    let mut parts = Vec::new();
    if projects > 1 {
        parts.push(span(&count(projects, "project"), DEFAULT));
    }
    parts.push(span(&count(counts.all, "agent"), DEFAULT));
    parts.extend(counts.spans());
    let mut line = Vec::new();
    for part in parts {
        if !line.is_empty() {
            line.push(span(SEPARATOR, MUTED));
        }
        line.push(part);
    }
    line
}

/// The name of the directory of a project.
pub fn project_name(root: &Path) -> String {
    root.file_name().map_or_else(
        || "no project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn project_card(id: &str, root: &Path, agents: &[&OnMap], new: Option<&Value>) -> Value {
    let name = project_name(root);
    let lines = if agents.is_empty() {
        vec![vec![span("no agents yet", MUTED)]]
    } else {
        vec![
            vec![span(&count(agents.len(), "agent"), MUTED)],
            vec![Counts::of(agents.iter().copied()).line()],
        ]
    };
    json!({
        "id": id,
        "title": cut_chars(&name, MAX_TEXT),
        "actions": new.into_iter().collect::<Vec<_>>(),
        "card": { "label": "PROJECT", "border": "double", "style": INFO, "lines": lines },
    })
}

/// What an agent does now, or needs from the user.
pub fn doing(agent: &OnMap) -> Value {
    match (agent.state, agent.shown_now()) {
        (State::Waiting, now) => span(&format!("Needs you: {}", now.unwrap_or_default()), WARN),
        (State::Working, Some(now)) => span(&format!("Now: {now}"), MUTED),
        (State::Working, None) => span("Turn started", MUTED),
        (State::Idle, _) if agent.task.is_some() => span("Turn ended", MUTED),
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

/// The card of `agent`. One of another Ruvi only says where it is.
pub fn agent_card(id: &str, agent: &OnMap, new: Option<&Value>, keys: &KeysConfig) -> Value {
    let task = match &agent.task {
        Some(task) => vec![span("Task: ", MUTED), span(task, DEFAULT)],
        None => vec![span("No message yet", MUTED)],
    };
    let now = doing(agent);
    let style = agent.state.style();
    let open = if agent.elsewhere { WHERE } else { "open" };
    let mut actions = vec![json!({ "id": OPEN, "label": open })];
    actions.extend(new.cloned());
    if !agent.elsewhere {
        actions.extend(agent_actions(agent, keys));
    }
    json!({
        "id": id,
        "title": cut_chars(&agent.id, MAX_TEXT),
        "actions": actions,
        "card": {
            "label": "AGENT",
            "border": "none",
            "style": style,
            "status": span(agent.state.name(), style),
            "lines": [task, [now]],
        },
    })
}

#[cfg(test)]
#[path = "agents_map_cards_tests.rs"]
mod tests;
