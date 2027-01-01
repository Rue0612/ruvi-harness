//! What one open Ruvi says to the others (harness decisions `0085` and
//! `0143`): its project, the teams, goals and agents of it, and what waits
//! there for the user. It is one line of JSON, and there is nothing in it
//! that asks for something.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use ruvi_harnessd::Partner;
use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::hidden_chars::is_hidden;
use ruvi_harnessd::worktrees::is_agent_id;
use serde::{Deserialize, Serialize};

use crate::agents_map_cards::{MAX_TEXT, State};
use crate::team_list::GoalState;

/// Grows with every change of [`Said`]. Another one is not read.
const VERSION: u32 = 3;
/// Most Ruvis that tell each other.
pub const MOST_RUVIS: usize = 32;
/// Most teams, goals, agents and things that wait, of each, in one message.
pub const MOST_THINGS: usize = 64;
/// Longest text of one thing, in characters.
const MAX_WORDS: usize = 256;
/// Most tasks of one goal: more than a plan can have.
const MAX_TASKS: usize = 1000;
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
    pub teams: Vec<Team>,
    pub goals: Vec<Goal>,
    pub agents: Vec<Agent>,
    pub pending: Vec<Waits>,
}

/// A team in the project of another Ruvi.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Team {
    pub id: String,
    pub name: String,
    /// The other project, when the team works on two (decision `0153`).
    pub with: Option<Partner>,
}

/// Where a goal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalIs {
    /// A plan that waits for the user's yes.
    Draft,
    Waiting,
    Running,
    Paused,
    Stopped,
    Done,
}

impl From<GoalIs> for GoalState {
    fn from(state: GoalIs) -> Self {
        match state {
            GoalIs::Draft => Self::Draft,
            GoalIs::Waiting => Self::Waiting,
            GoalIs::Running => Self::Running,
            GoalIs::Paused => Self::Paused,
            GoalIs::Stopped => Self::Stopped,
            GoalIs::Done => Self::Done,
        }
    }
}

/// A goal of the teams in the project of another Ruvi.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    pub id: String,
    pub name: String,
    pub state: GoalIs,
    /// How many of its tasks are done.
    pub done: usize,
    /// How many have not started.
    pub next: usize,
    /// How many it has, without those that the user left out.
    pub total: usize,
    /// The ids of the teams that work on it.
    pub teams: Vec<String>,
}

/// An agent that runs in the project of another Ruvi.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    pub state: State,
    pub task: Option<String>,
    pub now: Option<String>,
    /// The id of the goal it works on.
    pub goal: Option<String>,
    /// The id of its team. Without one, a goal of several teams doesn't say
    /// in which it works.
    pub team: Option<String>,
}

/// What the pending list calls a team that another project shares. Each Ruvi
/// finds its own, so none is told.
pub const KIND_TEAM: &str = "team";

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
    /// The id of the goal it is about, if one.
    pub goal: Option<String>,
}

/// `text` on one line, with nothing that hides or moves what is around it.
fn clean(text: &str, most: usize) -> String {
    cut_chars(&text.replace(is_hidden, " "), most)
}

/// Takes `id` away when it is none of `known`.
fn only_known(id: &mut Option<String>, known: &BTreeSet<String>) {
    *id = id.take().filter(|id| known.contains(id));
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
    /// What is said, cut to what another Ruvi takes.
    pub fn new(project: Option<&Path>, what: There) -> Self {
        let said = Self {
            version: VERSION,
            slot: 0,
            project: project.filter(|path| is_project(path)).map(Path::to_owned),
            teams: what.teams,
            goals: what.goals,
            agents: what.agents,
            pending: what.pending,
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
        self.teams.retain(|team| is_agent_id(&team.id));
        self.goals.retain(|goal| is_agent_id(&goal.id));
        self.agents.retain(|agent| is_agent_id(&agent.id));
        self.teams.truncate(MOST_THINGS);
        self.goals.truncate(MOST_THINGS);
        self.agents.truncate(MOST_THINGS);
        self.pending.truncate(MOST_THINGS);
        // What is of a goal or a team that isn't here would be on no screen.
        let teams = self.teams.iter().map(|team| team.id.clone()).collect();
        let goals = self.goals.iter().map(|goal| goal.id.clone()).collect();
        for team in &mut self.teams {
            team.name = clean(&team.name, MAX_TEXT);
            team.with = team.with.take().filter(Partner::is_valid);
        }
        for goal in &mut self.goals {
            goal.clean(&teams);
        }
        for agent in &mut self.agents {
            for text in [&mut agent.task, &mut agent.now].into_iter().flatten() {
                *text = clean(text, MAX_WORDS);
            }
            only_known(&mut agent.goal, &goals);
            only_known(&mut agent.team, &teams);
        }
        for waits in &mut self.pending {
            waits.text = clean(&waits.text, MAX_WORDS);
            waits.place = clean(&waits.place, MAX_WORDS);
            waits.agent = waits.agent.take().filter(|id| is_agent_id(id));
            only_known(&mut waits.goal, &goals);
        }
        self
    }
}

impl Goal {
    /// Leaves words that can be shown, numbers that fit each other and each
    /// of the `known` teams once.
    fn clean(&mut self, known: &BTreeSet<String>) {
        self.name = clean(&self.name, MAX_TEXT);
        self.total = self.total.min(MAX_TASKS);
        self.done = self.done.min(self.total);
        self.next = self.next.min(self.total - self.done);
        let mut seen = BTreeSet::new();
        self.teams
            .retain(|id| known.contains(id) && seen.insert(id.clone()));
    }
}

/// What is said about one project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct There {
    pub teams: Vec<Team>,
    pub goals: Vec<Goal>,
    pub agents: Vec<Agent>,
    pub pending: Vec<Waits>,
}

/// Puts those of `more` in `all` that have an id of their own.
fn add_new<T: Clone>(all: &mut Vec<T>, more: &[T], id: impl Fn(&T) -> &str) {
    for one in more {
        if all.iter().all(|known| id(known) != id(one)) {
            all.push(one.clone());
        }
    }
}

/// What was `heard`, by project and without the `own` one. Of a project that
/// is open twice every team, goal and agent counts once. An agent waits when
/// one Ruvi says so: each knows only its own chats.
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
        add_new(&mut there.teams, &said.teams, |team| &team.id);
        add_new(&mut there.goals, &said.goals, |goal| &goal.id);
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
