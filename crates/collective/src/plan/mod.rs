//! The plan of a team of agents (`docs/collective-design.md` §3, decision
//! `0030`).
//!
//! A model writes it, so every part is untrusted: sizes are capped, unknown
//! fields are refused, and names take a small set of characters, so none can
//! hide or look like another. Goals, conventions and test code are free text:
//! whoever shows them must also show their invisible characters.
//!
//! Pure data and functions, with no I/O: [`check`](Plan::check) finds what is
//! wrong with a plan, and [`shape`](Plan::shape) says how many agents fit it.

mod check;
mod item;
mod lines;
mod shape;

#[cfg(test)]
mod check_tests;
#[cfg(test)]
mod item_tests;
#[cfg(test)]
mod lines_tests;
#[cfg(test)]
mod shape_tests;

use serde::{Deserialize, Serialize};

pub use self::check::{MAX_SIGNATURE_CHARS, Part, Problem};
pub use self::item::{Item, ItemError, MAX_ITEM_BYTES};
pub use self::lines::LineProblem;
pub use self::shape::{Shape, TeamSize};

/// Largest plan, in bytes. A person reads all of it.
pub const MAX_PLAN_BYTES: usize = 64 * 1024;

/// What a team of agents will do, as the planner wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// What the user asked for, in one sentence.
    pub goal: String,
    /// Rules every agent follows.
    #[serde(default)]
    pub conventions: Vec<String>,
    /// What crosses from one task to another.
    #[serde(default, rename = "contract")]
    pub contracts: Vec<Contract>,
    /// The work, one agent for each.
    #[serde(rename = "task")]
    pub tasks: Vec<Task>,
}

impl Plan {
    /// The task called `id`.
    #[must_use]
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    /// The contracts with one of `names`.
    #[must_use]
    pub fn contracts_called(&self, names: &[String]) -> Vec<&Contract> {
        let wanted = |contract: &&Contract| names.contains(&contract.name);
        self.contracts.iter().filter(wanted).collect()
    }
}

/// A function or type that one task writes and others use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    /// Its name in the plan.
    pub name: String,
    /// Where it will be.
    pub item: Item,
    /// Its Rust signature: names and types only.
    pub signature: String,
}

/// The work of one agent: a piece, in the design.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// Its name in the plan.
    pub id: String,
    /// What it has to do.
    pub goal: String,
    /// How much work it is, next to the others.
    pub size: Size,
    /// The code that only this task changes.
    pub owns: Vec<Item>,
    /// The contracts it writes.
    #[serde(default)]
    pub provides: Vec<String>,
    /// The contracts it uses. It does not wait for them: it starts from
    /// their signatures.
    #[serde(default)]
    pub needs: Vec<String>,
    /// The tasks that have to be done before it starts.
    #[serde(default)]
    pub after: Vec<String>,
    /// The test that judges it.
    pub test: JudgingTest,
}

/// How much work a task is, next to the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    Small,
    Medium,
    Large,
}

/// The test that says whether a task is done. Its agent does not see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JudgingTest {
    /// The new file it goes in, which no task owns.
    pub file: Item,
    /// The name of its function.
    pub name: String,
    /// The whole file.
    pub code: String,
}

/// Why a text is not a plan at all.
#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    /// Over [`MAX_PLAN_BYTES`].
    #[error("the plan has {0} bytes, and the limit is {MAX_PLAN_BYTES}")]
    TooLong(usize),
    /// Not the plan's format.
    #[error("{0}")]
    Format(#[from] toml::de::Error),
}

impl Plan {
    /// A small plan that passes every check, to show the format.
    pub const EXAMPLE: &str = include_str!("example.toml");

    /// Reads a plan from TOML. It still has to pass [`Self::check`].
    ///
    /// # Errors
    ///
    /// [`PlanError`] for a text that is too long or not a plan.
    pub fn from_toml(text: &str) -> Result<Self, PlanError> {
        if text.len() > MAX_PLAN_BYTES {
            return Err(PlanError::TooLong(text.len()));
        }
        Ok(toml::from_str(text)?)
    }
}
