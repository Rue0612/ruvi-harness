//! The line of the text where each problem of a plan is, for a person who
//! edits it.
//!
//! The plan itself does not keep where each part was: only an editor needs
//! it, so the text is read once more, with positions.

use std::ops::Range;

use serde::Deserialize;
use toml::Spanned;

use super::check::Part;
use super::{MAX_PLAN_BYTES, Plan, Problem};

/// One thing wrong with the text of a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineProblem {
    /// Its line, from 1.
    pub line: usize,
    /// What is wrong. It may quote the text.
    pub message: String,
}

/// The same fields as a [`Plan`], with where each one is.
#[derive(Deserialize)]
struct Places {
    goal: Place,
    #[serde(default)]
    conventions: Vec<Place>,
    #[serde(default, rename = "contract")]
    contracts: Vec<ContractPlaces>,
    #[serde(rename = "task")]
    tasks: Vec<TaskPlaces>,
}

type Place = Spanned<String>;

#[derive(Deserialize)]
struct ContractPlaces {
    name: Place,
    item: Place,
    signature: Place,
}

#[derive(Deserialize)]
struct TaskPlaces {
    id: Place,
    goal: Place,
    owns: Vec<Place>,
    #[serde(default)]
    provides: Vec<Place>,
    #[serde(default)]
    needs: Vec<Place>,
    #[serde(default)]
    after: Vec<Place>,
    test: TestPlaces,
}

#[derive(Deserialize)]
struct TestPlaces {
    file: Place,
    name: Place,
}

impl Plan {
    /// Reads a plan that passes every check.
    ///
    /// # Errors
    ///
    /// Everything wrong with it, in the order of the lines.
    pub fn read(text: &str) -> Result<Self, Vec<LineProblem>> {
        if text.len() > MAX_PLAN_BYTES {
            let message = format!(
                "the plan has {} bytes, and the limit is {MAX_PLAN_BYTES}",
                text.len()
            );
            return Err(vec![LineProblem { line: 1, message }]);
        }
        let at = |span: Option<Range<usize>>, message: String| LineProblem {
            line: span.map_or(1, |span| line_of(text, span.start)),
            message,
        };
        let format = |err: toml::de::Error| vec![at(err.span(), err.message().to_owned())];
        let plan: Self = toml::from_str(text).map_err(format)?;
        let problems = plan.check();
        if problems.is_empty() {
            return Ok(plan);
        }
        let places: Places = toml::from_str(text).map_err(format)?;
        let mut problems: Vec<LineProblem> = problems
            .iter()
            .map(|problem| at(places.of(&plan, problem), problem.to_string()))
            .collect();
        problems.sort_by_key(|problem| problem.line);
        Err(problems)
    }

    /// Where this plan, read from `text`, is not `old` with another task
    /// `id`: the agents of the others have what `old` says.
    pub(crate) fn only_changes(&self, id: &str, old: &Self, text: &str) -> Vec<LineProblem> {
        let mut problems = Vec::new();
        let mut wrong = |line, what: &str| {
            let message = format!("only task `{id}` can change now, not {what}");
            problems.push(LineProblem { line, message });
        };
        if self.goal != old.goal {
            wrong(1, "the goal");
        }
        if self.conventions != old.conventions {
            wrong(1, "the conventions");
        }
        if self.contracts != old.contracts {
            wrong(1, "the contracts");
        }
        let ids =
            |plan: &Self| -> Vec<String> { plan.tasks.iter().map(|t| t.id.clone()).collect() };
        if ids(self) == ids(old) {
            for (now, was) in self.tasks.iter().zip(&old.tasks) {
                if now.id != id && now != was {
                    let what = format!("task `{}`", now.id);
                    wrong(Self::line_of_task(&now.id, text), &what);
                }
            }
        } else {
            wrong(1, "which tasks there are, their names or their order");
        }
        problems
    }

    /// The line of `text`, which says a plan, where the task `id` is named.
    pub(crate) fn line_of_task(id: &str, text: &str) -> usize {
        let places = toml::from_str::<Places>(text).ok();
        let span = places.and_then(|places| Some(places.task(id)?.id.span()));
        span.map_or(1, |span| line_of(text, span.start))
    }

    /// The whole plan as text, for an editor. [`Self::read`] takes it back.
    ///
    /// # Errors
    ///
    /// When it has no such form, which no plan that was read has.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }
}

/// The line of the byte `at`, from 1.
fn line_of(text: &str, at: usize) -> usize {
    let before = text.as_bytes().iter().take(at);
    before.filter(|byte| **byte == b'\n').count() + 1
}

/// The first of `places` that says `name`.
fn called<'a>(name: &str, places: impl IntoIterator<Item = &'a Place>) -> Option<&'a Place> {
    places.into_iter().find(|place| place.get_ref() == name)
}

impl Places {
    fn task(&self, id: &str) -> Option<&TaskPlaces> {
        self.tasks.iter().find(|task| task.id.get_ref() == id)
    }

    fn contract(&self, name: &str) -> Option<&ContractPlaces> {
        self.contracts.iter().find(|c| c.name.get_ref() == name)
    }

    fn of(&self, plan: &Plan, problem: &Problem) -> Option<Range<usize>> {
        let place = match problem {
            Problem::Empty => None,
            Problem::TooMany { what, limit, .. } => self.first_over(what, *limit),
            Problem::Length { what, .. } | Problem::Name { what } => self.part(*what),
            Problem::SameName { name, .. } => {
                let tasks = self.tasks.iter().map(|task| &task.id);
                let contracts = self.contracts.iter().map(|c| &c.name);
                let mut same = tasks.chain(contracts).filter(|p| p.get_ref() == name);
                same.nth(1)
            }
            Problem::OwnsNothing(task) => self.task(task).map(|task| &task.id),
            Problem::Overlap { second, item, .. } => {
                // The later one: what came first is taken.
                let owns = &plan.tasks.iter().find(|task| &task.id == second)?.owns;
                let at = owns.iter().position(|own| own.overlaps(item))?;
                self.task(second)?.owns.get(at)
            }
            Problem::Unknown { task, name, .. } => {
                let task = self.task(task)?;
                let named = task.provides.iter().chain(&task.needs).chain(&task.after);
                let mut named = named.into_iter();
                named.find(|place| place.get_ref().escape_default().to_string() == *name)
            }
            Problem::Providers { name, .. } | Problem::Unused(name) => {
                self.contract(name).map(|c| &c.name)
            }
            Problem::ContractNotOwned { name, .. } | Problem::ContractNotSymbol(name) => {
                self.contract(name).map(|c| &c.item)
            }
            Problem::Signature(name) => self.contract(name).map(|c| &c.signature),
            Problem::Circle(tasks) => {
                let first = self.task(tasks.first()?)?;
                // It waits for the next one by name, or for a contract of it.
                let waits = called(tasks.get(1)?, &first.after);
                waits.or_else(|| first.needs.first()).or(Some(&first.id))
            }
            Problem::TestPlace(task) | Problem::TestShared { task, .. } => {
                self.task(task).map(|task| &task.test.file)
            }
            Problem::TestMissing { task, .. } => self.task(task).map(|task| &task.test.name),
        };
        place.map(Spanned::span)
    }

    /// The first one more than there can be.
    fn first_over(&self, what: &str, limit: usize) -> Option<&Place> {
        match what {
            super::check::TASKS => self.tasks.get(limit).map(|task| &task.id),
            super::check::CONTRACTS => self.contracts.get(limit).map(|c| &c.name),
            super::check::CONVENTIONS => self.conventions.get(limit),
            _ => self.tasks.iter().find_map(|task| task.owns.get(limit)),
        }
    }

    fn part(&self, part: Part) -> Option<&Place> {
        let task = |at: usize| self.tasks.get(at - 1);
        let contract = |at: usize| self.contracts.get(at - 1);
        match part {
            Part::Goal => Some(&self.goal),
            Part::Convention(at) => self.conventions.get(at - 1),
            Part::Contract(at) => contract(at).map(|c| &c.name),
            Part::Signature(at) => contract(at).map(|c| &c.signature),
            Part::Task(at) => task(at).map(|task| &task.id),
            Part::TaskGoal(at) => task(at).map(|task| &task.goal),
            Part::Test(at) => task(at).map(|task| &task.test.name),
        }
    }
}
