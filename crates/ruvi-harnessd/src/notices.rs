//! What the user wants to be told of when it happens (decision `0097`).
//!
//! `<shared dir>/notices.json` holds it for all projects. The plugin shows
//! the messages; the daemon only keeps the choices.

use serde::{Deserialize, Serialize};

use crate::shared::{SharedDir, SharedValue};

/// The file, in the shared folder.
const NOTICES_FILE: &str = "notices.json";
/// Failed tests of a task before the user is told, until they choose.
const DEFAULT_FAILING: usize = 3;

/// What the user is told of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Saved {
    /// An agent has a question, a review, or gave up.
    pub needs_you: bool,
    /// A plan waits for a yes.
    pub plan: bool,
    /// All tasks of a goal were accepted.
    pub done: bool,
    /// The test of a task failed this many times. `None` never tells it.
    pub failing: Option<usize>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            needs_you: true,
            plan: true,
            done: true,
            failing: Some(DEFAULT_FAILING),
        }
    }
}

/// One new choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "notice", rename_all = "camelCase")]
pub enum Choice {
    NeedsYou { on: bool },
    Plan { on: bool },
    Done { on: bool },
    Failing { after: Option<usize> },
}

impl Saved {
    /// Takes `choice`.
    pub const fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::NeedsYou { on } => self.needs_you = on,
            Choice::Plan { on } => self.plan = on,
            Choice::Done { on } => self.done = on,
            Choice::Failing { after } => self.failing = after,
        }
    }
}

/// The choices on disk, for the services of all projects.
pub type Notices = SharedValue<Saved>;

impl Notices {
    /// The choices in `dir`.
    #[must_use]
    pub fn of(dir: &SharedDir) -> Self {
        Self::new(dir, NOTICES_FILE)
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
