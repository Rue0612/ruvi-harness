//! What is wrong with a roadmap. Every problem is found at once, so the user
//! can fix them in one go.

use std::collections::BTreeSet;

use super::decision::{MAX_NUMBER_DIGITS, is_number};
use super::{Roadmap, Task};

/// Most tasks of a roadmap.
pub const MAX_TASKS: usize = 500;
/// Most tasks that one needs.
const MAX_NEEDS: usize = 40;
/// Longest id, number, or name of a service, in characters.
const MAX_ID_CHARS: usize = 60;
/// Longest name, stage or owner, in characters.
pub(super) const MAX_TEXT_CHARS: usize = 200;

/// One thing wrong with a roadmap. A task is named by its place, from 1.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// Over [`MAX_TASKS`].
    #[error("the plan has {0} tasks, and the limit is {MAX_TASKS}")]
    TooManyTasks(usize),
    /// A task needs too many others.
    #[error("task {0} needs more than {MAX_NEEDS} others")]
    TooManyNeeds(usize),
    /// A text that is empty, too long, or has line breaks.
    #[error("the {what} of task {task} must be one line of 1 to {limit} characters")]
    Text {
        /// The task.
        task: usize,
        /// Which text.
        what: &'static str,
        /// The most it can have.
        limit: usize,
    },
    /// A number or id that two tasks have.
    #[error("task {task} is called `{name}` like another; for a new task, leave out `id`")]
    SameName {
        /// The second one.
        task: usize,
        /// What both are called.
        name: String,
    },
    /// Two tasks for one of another service.
    #[error("task {0} has the same source as another")]
    SameSource(usize),
    /// Not the number of a decision.
    #[error("the adr of task {0} must be a number of 1 to {MAX_NUMBER_DIGITS} digits, like `0107`")]
    Adr(usize),
    /// A task needs one that is not there.
    #[error("task {task} needs `{need}`, which is not in the plan")]
    Unknown {
        /// The task.
        task: usize,
        /// What it needs.
        need: String,
    },
    /// A task that could never start.
    #[error("task {0} needs itself, directly or through others")]
    Circle(usize),
}

impl Roadmap {
    /// Everything wrong with it; nothing when it can be used.
    #[must_use]
    pub fn check(&self) -> Vec<Problem> {
        if self.tasks.len() > MAX_TASKS {
            return vec![Problem::TooManyTasks(self.tasks.len())];
        }
        let mut problems = Vec::new();
        let (mut names, mut sources) = (BTreeSet::new(), BTreeSet::new());
        let places = self.places();
        for (task, at) in (1..).zip(&self.tasks) {
            problems.extend(wrong_texts(task, at));
            for name in at.names().filter(|name| !names.insert(*name)) {
                let name = name.to_owned();
                problems.push(Problem::SameName { task, name });
            }
            if at.source.as_ref().is_some_and(|new| !sources.insert(new)) {
                problems.push(Problem::SameSource(task));
            }
            if at.adr.as_deref().is_some_and(|adr| !is_number(adr)) {
                problems.push(Problem::Adr(task));
            }
            if at.needs.len() > MAX_NEEDS {
                problems.push(Problem::TooManyNeeds(task));
            }
            let unknown = |need: &&String| !places.contains_key(need.as_str());
            problems.extend(at.needs.iter().filter(unknown).map(|need| {
                let need = need.clone();
                Problem::Unknown { task, need }
            }));
        }
        problems.extend(self.circle().map(|place| Problem::Circle(place + 1)));
        problems
    }

    /// The place of a task that needs itself, when there is one.
    fn circle(&self) -> Option<usize> {
        let places = self.places();
        let needs = |place: usize| {
            let needs = self.tasks[place].needs.iter();
            needs.filter_map(|need| places.get(need.as_str()).copied())
        };
        let mut left: BTreeSet<usize> = (0..self.tasks.len()).collect();
        loop {
            let ready = |place: &usize| needs(*place).all(|need| !left.contains(&need));
            let ready: Vec<usize> = left.iter().copied().filter(ready).collect();
            if ready.is_empty() {
                break;
            }
            left.retain(|place| !ready.contains(place));
        }
        // Each one left needs another one left, so after as many steps as
        // there are tasks the walk goes round in a circle.
        let first = left.first().copied()?;
        (0..left.len()).try_fold(first, |place, _| {
            needs(place).find(|need| left.contains(need))
        })
    }
}

/// The texts of the task at `task` that can't be shown on one line.
fn wrong_texts(task: usize, at: &Task) -> impl Iterator<Item = Problem> {
    let source = at.source.as_ref();
    let texts = [
        ("id", at.id.as_ref(), MAX_ID_CHARS),
        ("number", at.number.as_ref(), MAX_ID_CHARS),
        ("name", Some(&at.name), MAX_TEXT_CHARS),
        ("stage", at.stage.as_ref(), MAX_TEXT_CHARS),
        ("owner", at.owner.as_ref(), MAX_TEXT_CHARS),
        ("team", at.team.as_ref(), MAX_ID_CHARS),
        ("service", source.map(|from| &from.service), MAX_ID_CHARS),
        ("source's id", source.map(|from| &from.id), MAX_ID_CHARS),
    ];
    let wrong = |text: &String, limit: usize| {
        text.trim().is_empty() || text.chars().count() > limit || text.chars().any(char::is_control)
    };
    texts.into_iter().filter_map(move |(what, text, limit)| {
        text.filter(|text| wrong(text, limit))
            .map(|_| Problem::Text { task, what, limit })
    })
}
