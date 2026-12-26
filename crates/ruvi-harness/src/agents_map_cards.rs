//! What the map of agents shows: a card for each project, with its running
//! agents around it (harness decision `0023`).
//!
//! Every word and count comes from the daemon's `agent/list` and from what
//! waits for the user in this Ruvi; nothing is guessed.

use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat_output::{ChatOut, tool};
use crate::outcome::Agent;

/// What the cards send for `<CR>` on an agent, and for lifecycle actions.
pub const OPEN: &str = "open";
pub const NEW: &str = "new";
pub const CANCEL: &str = "cancel";
pub const STOP: &str = "stop";
/// Most cards in one map, and the longest text of one: Ruvi refuses more
/// (`:help plugin-api`).
const MAX_CARDS: usize = 64;
const MAX_TEXT: usize = 80;
/// Between the counts of the first line.
const SEPARATOR: &str = " · ";

/// Styles of Ruvi's `ui/flow`.
const DEFAULT: &str = "default";
pub const MUTED: &str = "muted";
const INFO: &str = "info";
const WARN: &str = "warn";
const RISK: &str = "risk";
const OK: &str = "ok";

/// What an agent does, as `agent/list` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Idle,
    Working,
    Waiting,
    Blocked,
}

impl State {
    const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Blocked => "blocked",
        }
    }

    const fn style(self) -> &'static str {
        match self {
            Self::Idle => OK,
            Self::Working => INFO,
            Self::Waiting => WARN,
            Self::Blocked => RISK,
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
    state: State,
    task: Option<String>,
    now: Option<String>,
}

/// An answer of `agent/list`, and its number, to wait for the next one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Running {
    pub agents: Vec<OnMap>,
    pub seen: u64,
}

/// A map, ready to send.
pub struct Cards {
    pub nodes: Vec<Value>,
    pub edges: Vec<Value>,
    pub summary: Vec<Value>,
    /// The card to start on: the first blocked or waiting agent.
    pub first: Option<String>,
    /// The agent of each agent card.
    pub agents: HashMap<String, OnMap>,
    /// The repository root of each project card.
    pub projects: HashMap<String, PathBuf>,
}

/// Pre-built card action objects for the map's configurable keys.
struct CardActions {
    new: Value,
    cancel: Value,
    stop: Value,
}

fn card_key(raw: &str) -> Option<char> {
    let mut chars = raw.chars();
    chars
        .next()
        .filter(|_| chars.next().is_none())
        .filter(char::is_ascii_alphanumeric)
}

fn span(text: &str, style: &str) -> Value {
    json!({ "text": cut_chars(text, MAX_TEXT), "style": style })
}

/// The id of the card of `path`: the same each time the map is sent, and
/// short, since Ruvi refuses long ones.
fn card_id(kind: &str, path: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    format!("{kind}{:016x}", hasher.finish())
}

/// `1 agent`, `2 agents`.
fn count(number: usize, name: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {name}{plural}")
}

/// How many agents are in each state.
#[derive(Clone, Copy, Default)]
struct Counts {
    all: usize,
    working: usize,
    waiting: usize,
    blocked: usize,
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
                State::Blocked => &mut counts.blocked,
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
            (self.blocked, "blocked", RISK),
            (self.idle, "idle", OK),
        ];
        let some = states.into_iter().filter(|(number, ..)| *number > 0);
        some.map(|(number, name, style)| span(&format!("{number} {name}"), style))
            .collect()
    }

    /// The last line of a project: who is blocked or waits, or what they all do.
    fn line(self) -> Value {
        if self.blocked > 0 {
            span(&format!("{} blocked", self.blocked), RISK)
        } else if self.waiting > 0 {
            span(&format!("{} waiting for you", self.waiting), WARN)
        } else if self.idle > 0 {
            span(&format!("{} idle", self.idle), OK)
        } else {
            span("all working", INFO)
        }
    }
}

/// The map of `running`. `needs` says what agents need from the user in this
/// Ruvi, and `own` is its project, which shows even without agents. `keys`
/// gives the single-character card keys for new, cancel, and stop.
pub fn cards(
    running: &Running,
    needs: &HashMap<Agent, String>,
    own: Option<&Path>,
    keys: &KeysConfig,
) -> Cards {
    let mut agents = running.agents.clone();
    for agent in &mut agents {
        // Only the daemon knows about a question or block; only this Ruvi, the rest.
        let owed = needs.get(&(agent.repo_root.clone(), agent.id.clone()));
        if let Some(owed) = owed.filter(|_| !matches!(agent.state, State::Waiting | State::Blocked))
        {
            agent.state = State::Waiting;
            agent.now = Some(owed.clone());
        }
    }
    let mut projects: BTreeMap<&Path, Vec<&OnMap>> = BTreeMap::new();
    for agent in &agents {
        projects.entry(&agent.repo_root).or_default().push(agent);
    }
    if projects.is_empty() {
        projects.insert(own.unwrap_or(Path::new("")), Vec::new());
    }
    let actions = CardActions {
        new: json!({ "id": NEW, "label": "new agent", "key": card_key(&keys.new_agent) }),
        cancel: json!({ "id": CANCEL, "label": "cancel", "key": card_key(&keys.cancel_agent) }),
        stop: json!({ "id": STOP, "label": "stop", "key": card_key(&keys.stop_agent) }),
    };
    let mut map = Cards {
        nodes: Vec::new(),
        edges: Vec::new(),
        summary: summary(projects.len(), Counts::of(&agents)),
        first: None,
        agents: HashMap::new(),
        projects: HashMap::new(),
    };
    let mut first_blocked = None;
    let mut first_waiting = None;
    let mut left_out = 0;
    // This Ruvi's own project first.
    let (mine, others): (Vec<_>, Vec<_>) = projects.iter().partition(|(p, _)| Some(**p) == own);
    for (root, agents) in mine.into_iter().chain(others) {
        if map.nodes.len() == MAX_CARDS {
            left_out += agents.len();
            continue;
        }
        let project = card_id("p", root);
        map.nodes
            .push(project_card(&project, root, agents, &actions.new));
        if !root.as_os_str().is_empty() {
            map.projects.insert(project.clone(), root.to_path_buf());
        }
        for agent in agents {
            if map.nodes.len() == MAX_CARDS {
                left_out += 1;
                continue;
            }
            // A worktree belongs to one agent, whatever its id.
            let id = card_id("a", &agent.worktree);
            map.nodes.push(agent_card(&id, agent, &actions));
            // A Ruvi without this layout doesn't know this style and refuses
            // the map, instead of showing it as a review's.
            map.edges
                .push(json!({ "from": project, "to": id, "style": MUTED }));
            if agent.state == State::Blocked && first_blocked.is_none() {
                first_blocked = Some(id.clone());
            } else if agent.state == State::Waiting && first_waiting.is_none() {
                first_waiting = Some(id.clone());
            }
            map.agents.insert(id, (*agent).clone());
        }
    }
    map.first = first_blocked.or(first_waiting);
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

fn project_card(id: &str, root: &Path, agents: &[&OnMap], new: &Value) -> Value {
    let name = root.file_name().map_or_else(
        || "no project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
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
        "actions": [new],
        "card": { "label": "PROJECT", "border": "double", "style": INFO, "lines": lines },
    })
}

fn agent_card(id: &str, agent: &OnMap, actions: &CardActions) -> Value {
    let task = match &agent.task {
        Some(task) => vec![span("Task: ", MUTED), span(task, DEFAULT)],
        None => vec![span("No message yet", MUTED)],
    };
    let worktree = format!("{}/", agent.worktree.display());
    let now = agent.now.as_deref().map(|now| match tool(now, &worktree) {
        ChatOut::Tool { text, .. } => text,
        ChatOut::Block(..) | ChatOut::Stream(_) => String::new(),
    });
    let now = match (agent.state, now) {
        (State::Blocked, _) => span(agent.now.as_deref().unwrap_or("Blocked"), RISK),
        (State::Waiting, now) => span(&format!("Needs you: {}", now.unwrap_or_default()), WARN),
        (State::Working, Some(now)) => span(&format!("Now: {now}"), MUTED),
        (State::Working, None) => span("Turn started", MUTED),
        (State::Idle, _) if agent.task.is_some() => span("Turn ended", MUTED),
        (State::Idle, _) => span("", MUTED),
    };
    let mut card_actions = vec![json!({ "id": OPEN, "label": "open" })];
    if matches!(agent.state, State::Working | State::Waiting) {
        card_actions.push(actions.cancel.clone());
    }
    card_actions.push(actions.stop.clone());
    card_actions.push(actions.new.clone());
    let style = agent.state.style();
    json!({
        "id": id,
        "title": cut_chars(&agent.id, MAX_TEXT),
        "actions": card_actions,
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
