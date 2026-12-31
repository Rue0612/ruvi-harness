//! The plan of the project as cards of its tab (harness decisions `0113` and
//! `0128`): what the card of a task says, and what the board and the timeline
//! need to know of it. Where it is on the map is in `team_map_plan`.
//!
//! Everything comes from the daemon's `roadmap/read`; nothing is guessed.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::{DEFAULT, INFO, MUTED, OK, SEPARATOR, WARN, span};
use crate::team_map_cards::{ACCENT, Card, action, labelled};

/// What the project's card sends to copy the tasks of `TASKS.md`.
pub const IMPORT: &str = "import";
/// What a card with a task sends to show all its text: a card cuts long names.
pub const READ_TASK: &str = "read_task";
/// The stage of tasks that name none.
const NO_STAGE: &str = "No stage";
/// The stages of the timeline: the work of this moment, and what comes after.
const NOW: &str = "Now";
const AFTER: &str = "After";

/// How far a task is, as `roadmap/read` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Waits,
    Free,
    Doing,
    Review,
    Done,
}

impl Status {
    /// The columns of the board, from left to right.
    pub const ALL: [Self; 5] = [
        Self::Waits,
        Self::Free,
        Self::Doing,
        Self::Review,
        Self::Done,
    ];

    pub const fn column(self) -> &'static str {
        match self {
            Self::Waits => "Waits",
            Self::Free => "Can start",
            Self::Doing => "Working",
            Self::Review => "Needs you",
            Self::Done => "Done",
        }
    }

    /// The stage of the timeline. What is done is on none.
    pub const fn stage(self) -> Option<&'static str> {
        match self {
            Self::Doing | Self::Review => Some(NOW),
            Self::Waits | Self::Free => Some(AFTER),
            Self::Done => None,
        }
    }

    pub const fn style(self) -> &'static str {
        match self {
            Self::Waits => MUTED,
            Self::Free => ACCENT,
            Self::Doing => INFO,
            Self::Review => WARN,
            Self::Done => OK,
        }
    }
}

/// One task of `roadmap/read`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Row {
    pub task: Task,
    pub status: Status,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Task {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub number: Option<String>,
    pub name: String,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub owner: Option<String>,
    /// The id of the team it is for.
    #[serde(default)]
    pub team: Option<String>,
    /// The number of the decision it follows.
    #[serde(default)]
    pub adr: Option<String>,
}

impl Task {
    /// What other cards call it.
    fn called(&self) -> &str {
        self.number.as_deref().unwrap_or(&self.name)
    }

    /// The stage it is in.
    pub fn stage(&self) -> &str {
        self.stage.as_deref().unwrap_or(NO_STAGE)
    }
}

/// A decision of the project, as `roadmap/decisions` tells it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Decision {
    pub number: String,
    pub title: String,
    /// Its file, from the project's root.
    pub path: String,
}

/// The project's decisions, the newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Decisions {
    pub decisions: Vec<Decision>,
    /// How many older ones there are.
    pub more: usize,
}

impl Decisions {
    /// How many there are.
    pub fn all(&self) -> usize {
        self.decisions.len() + self.more
    }
}

/// The tasks of a project, in the order of its plan.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    rows: Vec<Row>,
    /// The place of each task, by its number and its id.
    places: HashMap<String, usize>,
    decided: Decisions,
}

impl Plan {
    pub fn new(rows: Vec<Row>) -> Self {
        let mut places = HashMap::new();
        for (at, Row { task, .. }) in rows.iter().enumerate() {
            let names = [&task.number, &task.id].into_iter().flatten();
            places.extend(names.map(|name| (name.clone(), at)));
        }
        Self {
            rows,
            places,
            decided: Decisions::default(),
        }
    }

    /// The same plan beside the project's decisions.
    pub fn with(self, decided: Decisions) -> Self {
        Self { decided, ..self }
    }

    pub fn decided(&self) -> &Decisions {
        &self.decided
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The place of the task with the number or id `name`.
    pub fn place(&self, name: &str) -> Option<usize> {
        self.places.get(name).copied()
    }

    /// How many tasks are at `status`.
    pub fn count(&self, status: Status) -> usize {
        self.rows.iter().filter(|row| row.status == status).count()
    }

    /// The tasks that have to be done before the one at `at`.
    pub fn needs(&self, at: usize) -> impl Iterator<Item = usize> {
        let needs = self.rows[at].task.needs.iter();
        needs.filter_map(|need| self.place(need))
    }

    fn called<'a>(&'a self, need: &'a str) -> &'a str {
        let at = self.place(need);
        at.map_or(need, |at| self.rows[at].task.called())
    }

    /// All the text of the task at `at`.
    pub fn text(&self, at: usize) -> String {
        let task = &self.rows[at].task;
        let number = task.number.as_deref().map(|number| format!("{number} "));
        let text = format!("{}{}", number.unwrap_or_default(), task.name);
        if task.needs.is_empty() {
            text
        } else {
            format!("{text}{SEPARATOR}needs {}", task.needs.join(", "))
        }
    }

    /// The card of the task at `at`, when no agent and no team works on it.
    pub fn card(&self, at: usize) -> Card {
        let Row { task, status } = &self.rows[at];
        let style = status.style();
        let mut lines = vec![match task.owner.as_deref() {
            Some(owner) => vec![span(owner, DEFAULT)],
            None => vec![span("nobody", MUTED)],
        }];
        let (heading, others, color) = match status {
            Status::Waits => ("Needs: ", self.missing(at), DEFAULT),
            Status::Doing | Status::Review => ("Then: ", self.waiting_for(at), MUTED),
            Status::Free | Status::Done => ("", Vec::new(), MUTED),
        };
        if !others.is_empty() {
            lines.push(labelled(heading, &others.join(", "), color));
        }
        Card {
            title: task.name.clone(),
            label: "",
            border: "none",
            style,
            status: Some(span(&status.column().to_lowercase(), style)),
            waits: *status == Status::Review,
            lines,
            actions: vec![action(READ_TASK, "read it whole", "")],
        }
    }

    /// What the task at `at` needs that is not done yet.
    fn missing(&self, at: usize) -> Vec<&str> {
        let needs = self.rows[at].task.needs.iter();
        let missing = needs.filter(|need| {
            let place = self.place(need);
            place.is_none_or(|place| self.rows[place].status != Status::Done)
        });
        missing.map(|need| self.called(need)).collect()
    }

    /// The tasks that wait for the one at `at`.
    fn waiting_for(&self, at: usize) -> Vec<&str> {
        let all = self.rows.iter().enumerate();
        let after = all.filter(|(other, row)| {
            row.status == Status::Waits && self.needs(*other).any(|need| need == at)
        });
        after.map(|(_, row)| row.task.called()).collect()
    }
}

/// The columns of the project's board, as `ui/flow/open` takes them.
pub fn columns() -> Value {
    let column = |status: Status| json!({ "label": status.column(), "style": status.style() });
    json!(Status::ALL.map(column))
}

/// The stages of its timeline.
pub fn stages() -> Value {
    json!([{ "label": NOW }, { "label": AFTER }])
}

#[cfg(test)]
#[path = "roadmap_cards_tests.rs"]
mod tests;
