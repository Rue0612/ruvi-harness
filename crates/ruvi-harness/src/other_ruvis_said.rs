//! What one open Ruvi says to the others (harness decision `0083`): its
//! project, the agents of it and what waits there for the user. It is one
//! line of JSON, and there is nothing in it that asks for something.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::hidden_chars::is_hidden;
use ruvi_harnessd::worktrees::is_agent_id;
use serde::{Deserialize, Serialize};

use crate::agents_map_cards::State;

/// Grows with every change of [`Said`]. Another one is not read.
const VERSION: u32 = 1;
/// Most Ruvis that tell each other.
pub const MOST_RUVIS: usize = 32;
/// Most agents, and most things that wait, in one message.
pub const MOST_THINGS: usize = 64;
/// Longest text of one thing, in characters.
const MAX_WORDS: usize = 256;
/// Longest path of a project, in bytes.
const MAX_PATH: usize = 4096;
/// Longest message, in bytes.
pub const MAX_MESSAGE: usize = 512 * 1024;

/// All that a Ruvi says. Each message replaces the one before.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    version: u32,
    /// Which of the sockets is its own.
    pub slot: usize,
    /// The project that Ruvi opened, if any.
    pub project: Option<PathBuf>,
    pub agents: Vec<Agent>,
    pub pending: Vec<Waits>,
}

/// An agent that runs in the project of another Ruvi.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    pub state: State,
    pub task: Option<String>,
    pub now: Option<String>,
}

/// What waits, in the words of the pending list.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Permission,
    Review,
    Plan,
    Stuck,
    Limit,
}

impl Kind {
    /// The one that the pending list calls `name`.
    pub fn named(name: &str) -> Option<Self> {
        serde_json::from_value(name.into()).ok()
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Review => "review",
            Self::Plan => "plan",
            Self::Stuck => "stuck",
            Self::Limit => "limit",
        }
    }
}

/// One thing that waits for the user in another Ruvi.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waits {
    pub kind: Kind,
    pub text: String,
    /// Where it is in that project.
    pub place: String,
    /// The agent it is about, if one.
    pub agent: Option<String>,
}

/// `text` on one line, with nothing that hides or moves what is around it.
fn clean(text: &str, most: usize) -> String {
    cut_chars(&text.replace(is_hidden, " "), most)
}

/// Whether `path` names a project the way Ruvi does.
fn is_project(path: &Path) -> bool {
    let plain = |part| matches!(part, Component::RootDir | Component::Normal(_));
    let text = path.to_str();
    path.is_absolute()
        && path.components().all(plain)
        && text.is_some_and(|text| text.len() <= MAX_PATH && !text.contains(is_hidden))
}

impl Said {
    /// What a Ruvi with `project` says, cut to what another one takes.
    pub fn new(project: Option<&Path>, agents: Vec<Agent>, pending: Vec<Waits>) -> Self {
        let said = Self {
            version: VERSION,
            slot: 0,
            project: project.filter(|path| is_project(path)).map(Path::to_owned),
            agents,
            pending,
        };
        said.cleaned()
    }

    /// The message in `line`, when it is one.
    pub fn read(line: &[u8]) -> Option<Self> {
        let said: Self = serde_json::from_slice(line).ok()?;
        let known = said.version == VERSION
            && said.slot < MOST_RUVIS
            && said.project.as_deref().is_none_or(is_project);
        known.then(|| said.cleaned())
    }

    /// The message, with its end.
    pub fn line(&self) -> serde_json::Result<Vec<u8>> {
        let mut line = serde_json::to_vec(self)?;
        line.push(b'\n');
        Ok(line)
    }

    fn cleaned(mut self) -> Self {
        // An id is a name, and never words for the user.
        self.agents.retain(|agent| is_agent_id(&agent.id));
        self.agents.truncate(MOST_THINGS);
        self.pending.truncate(MOST_THINGS);
        for agent in &mut self.agents {
            for text in [&mut agent.task, &mut agent.now].into_iter().flatten() {
                *text = clean(text, MAX_WORDS);
            }
        }
        for waits in &mut self.pending {
            waits.text = clean(&waits.text, MAX_WORDS);
            waits.place = clean(&waits.place, MAX_WORDS);
            waits.agent = waits.agent.take().filter(|id| is_agent_id(id));
        }
        self
    }
}

/// What the other Ruvis said about one project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct There {
    pub agents: Vec<Agent>,
    pub pending: Vec<Waits>,
}

/// What was `heard`, by project and without the `own` one. Of a project that
/// is open twice every agent counts once, and waits when one Ruvi says so:
/// each knows only its own chats.
pub fn by_project<'a>(
    heard: impl IntoIterator<Item = &'a Said>,
    own: Option<&Path>,
) -> BTreeMap<PathBuf, There> {
    let mut projects: BTreeMap<PathBuf, There> = BTreeMap::new();
    for said in heard {
        let project = said.project.as_deref();
        let Some(project) = project.filter(|project| Some(*project) != own) else {
            continue;
        };
        let there = projects.entry(project.to_owned()).or_default();
        for agent in &said.agents {
            match there.agents.iter_mut().find(|known| known.id == agent.id) {
                Some(known) if agent.state == State::Waiting => known.clone_from(agent),
                Some(_) => {}
                None => there.agents.push(agent.clone()),
            }
        }
        for waits in &said.pending {
            if !there.pending.contains(waits) {
                there.pending.push(waits.clone());
            }
        }
    }
    projects
}

#[cfg(test)]
#[path = "other_ruvis_said_tests.rs"]
mod tests;
