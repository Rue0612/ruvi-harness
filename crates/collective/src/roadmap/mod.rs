//! The roadmap of a project: its tasks, what each needs and who has it
//! (decision `0107`). It is what the user calls the plan. In the code,
//! [`crate::plan`] is the work of one team.
//!
//! Pure data and functions, with no I/O. Names and stages are free text:
//! whoever shows them must also show their invisible characters.

mod check;
mod decision;
mod markdown;

#[cfg(test)]
mod decision_tests;
#[cfg(test)]
mod markdown_tests;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

pub use self::check::{MAX_TASKS, Problem};
pub use self::decision::{DECISIONS_DIR, Decision, decision_number};

/// Largest roadmap, in bytes.
pub const MAX_ROADMAP_BYTES: usize = 256 * 1024;

/// Every task of a project, in the user's order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roadmap {
    /// The tasks.
    #[serde(default, rename = "task")]
    pub tasks: Vec<Task>,
}

/// One thing to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// What a chat keeps to say which task it works on. It never changes.
    /// [`Roadmap::fill_ids`] writes a missing one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// How people call it, such as `T8.1`. It may change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    /// What it is, in a few words.
    pub name: String,
    /// The part of the roadmap it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// The number or id of each task that has to be done before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// The person who has it. An agent never owns a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The id of the team it is for: an area of the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// How far it is; none when nobody started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
    /// Where it comes from, when that is another service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// The number of the decision it follows, as in the name of its file in
    /// [`DECISIONS_DIR`]. The file may be missing: it can be on a branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adr: Option<String>,
}

/// How far a task is, as it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Someone works on it.
    Doing,
    /// The work waits for its owner.
    Review,
    /// Its owner said so.
    Done,
}

/// A task of another service, such as Jira.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Which service.
    pub service: String,
    /// What the task is called there.
    pub id: String,
}

/// Where a task is on the map: its [`State`], or what its needs say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Not started, and a task it needs is not done.
    Waits,
    /// Not started, and nothing is in the way.
    Free,
    /// As [`State::Doing`].
    Doing,
    /// As [`State::Review`].
    Review,
    /// As [`State::Done`].
    Done,
}

/// Why a text is not a roadmap at all.
#[derive(Debug, thiserror::Error)]
pub enum RoadmapError {
    /// Over [`MAX_ROADMAP_BYTES`].
    #[error("the plan has {0} bytes, and the limit is {MAX_ROADMAP_BYTES}")]
    TooLong(usize),
    /// Not the format.
    #[error("{0}")]
    Format(#[from] toml::de::Error),
}

impl Roadmap {
    /// A small one that passes every check, to show the format.
    pub const EXAMPLE: &str = include_str!("example.toml");

    /// Reads one from TOML. It still has to pass [`Self::check`].
    ///
    /// # Errors
    ///
    /// [`RoadmapError`] for a text that is too long or not a roadmap.
    pub fn from_toml(text: &str) -> Result<Self, RoadmapError> {
        if text.len() > MAX_ROADMAP_BYTES {
            return Err(RoadmapError::TooLong(text.len()));
        }
        Ok(toml::from_str(text)?)
    }

    /// The same as TOML. Comments of the text it was read from are not kept.
    ///
    /// # Errors
    ///
    /// When it can't be written as TOML.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string(self)
    }

    /// Gives an id to each task that has none, from `random`, which is asked
    /// again while its answer is taken.
    pub fn fill_ids(&mut self, mut random: impl FnMut() -> String) {
        let names = self.tasks.iter().flat_map(Task::names);
        let mut taken: BTreeSet<String> = names.map(str::to_owned).collect();
        for task in self.tasks.iter_mut().filter(|task| task.id.is_none()) {
            let mut id = random();
            while !taken.insert(id.clone()) {
                id = random();
            }
            task.id = Some(id);
        }
    }

    /// Whether a task has the id `id`.
    #[must_use]
    pub fn has(&self, id: &str) -> bool {
        self.tasks.iter().any(|task| task.id.as_deref() == Some(id))
    }

    /// The status of each task, in their order.
    #[must_use]
    pub fn statuses(&self) -> Vec<Status> {
        let places = self.places();
        let done = |need: &String| {
            let place = places.get(need.as_str());
            place.is_some_and(|&place| self.tasks[place].state == Some(State::Done))
        };
        let status = |task: &Task| match task.state {
            Some(State::Doing) => Status::Doing,
            Some(State::Review) => Status::Review,
            Some(State::Done) => Status::Done,
            None if task.needs.iter().all(done) => Status::Free,
            None => Status::Waits,
        };
        self.tasks.iter().map(status).collect()
    }

    /// The place of the task behind each number and id.
    fn places(&self) -> BTreeMap<&str, usize> {
        let tasks = self.tasks.iter().enumerate();
        tasks
            .flat_map(|(place, task)| task.names().map(move |name| (name, place)))
            .collect()
    }
}

impl Task {
    /// One with only a name.
    #[must_use]
    pub const fn new(name: String) -> Self {
        Self {
            id: None,
            number: None,
            name,
            stage: None,
            needs: Vec::new(),
            owner: None,
            team: None,
            state: None,
            source: None,
            adr: None,
        }
    }

    /// What `needs` may call it.
    fn names(&self) -> impl Iterator<Item = &str> {
        self.number.as_deref().into_iter().chain(self.id.as_deref())
    }
}
