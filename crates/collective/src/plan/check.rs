//! What is wrong with a plan. Every problem is found at once, so the planner
//! can fix them in one go.

use std::collections::{BTreeMap, BTreeSet};

use super::{Contract, Item, Plan, Task};

/// Most tasks of a plan.
pub const MAX_TASKS: usize = 24;
/// Most contracts of a plan.
pub const MAX_CONTRACTS: usize = 24;
/// Most conventions of a plan.
pub const MAX_CONVENTIONS: usize = 10;
/// Most places one task owns.
pub const MAX_OWNED: usize = 40;
/// Longest name of a task, a contract or a test, in characters.
pub const MAX_NAME_CHARS: usize = 60;
/// Longest goal or convention, in characters.
pub const MAX_TEXT_CHARS: usize = 400;
/// Longest signature of a contract, in characters.
pub const MAX_SIGNATURE_CHARS: usize = 1000;
/// What a signature may not have: comments, attributes and text values,
/// which could carry a message to the agent that reads it.
const NOT_IN_SIGNATURES: &[&str] = &["//", "/*", "#", "\""];
/// The directory of a crate's integration tests.
const TESTS_DIR: &str = "tests";
/// Files that have only tests, besides those in [`TESTS_DIR`].
const TESTS_SUFFIX: &str = "tests.rs";

/// What a plan has many of, in [`Problem::TooMany`].
pub(super) const TASKS: &str = "tasks";
pub(super) const CONTRACTS: &str = "contracts";
pub(super) const CONVENTIONS: &str = "conventions";

/// A part of a plan, by its place in it, from 1: its name may be what is
/// wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Part {
    /// What the whole plan is for.
    #[error("plan's goal")]
    Goal,
    /// A rule for every agent.
    #[error("convention {0}")]
    Convention(usize),
    /// A contract.
    #[error("contract {0}")]
    Contract(usize),
    /// What a contract promises.
    #[error("signature of contract {0}")]
    Signature(usize),
    /// A task.
    #[error("task {0}")]
    Task(usize),
    /// What a task has to do.
    #[error("goal of task {0}")]
    TaskGoal(usize),
    /// The test that judges a task.
    #[error("the test of task {0}")]
    Test(usize),
}

/// One thing wrong with a plan. Names are safe to show; free text is never
/// quoted.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// No tasks.
    #[error("the plan has no tasks")]
    Empty,
    /// More of something than a person can review.
    #[error("too many {what}: {count}, and the limit is {limit}")]
    TooMany {
        /// Of what.
        what: &'static str,
        /// How many there are.
        count: usize,
        /// How many there can be.
        limit: usize,
    },
    /// A text that is empty or too long.
    #[error("the {what} must have 1 to {limit} characters")]
    Length {
        /// Which text.
        what: Part,
        /// The most it can have.
        limit: usize,
    },
    /// A name with other characters than ASCII letters, digits, `_` and `-`.
    #[error("the name of {what} must have 1 to {MAX_NAME_CHARS} ASCII letters, digits, `_` or `-`")]
    Name {
        /// Whose name.
        what: Part,
    },
    /// Two tasks or two contracts with one name.
    #[error("two {what} are called `{name}`")]
    SameName {
        /// Tasks or contracts.
        what: &'static str,
        /// The name.
        name: String,
    },
    /// A task that owns nothing.
    #[error("task `{0}` owns no code")]
    OwnsNothing(String),
    /// Two tasks that own the same code, and may run at the same time.
    #[error(
        "tasks `{first}` and `{second}` both own `{item}`, and neither has the other in `after`"
    )]
    Overlap {
        /// The first task.
        first: String,
        /// The other one.
        second: String,
        /// What both own.
        item: Item,
    },
    /// A name that nothing in the plan has.
    #[error("task `{task}` names {what} `{name}`, which is not in the plan")]
    Unknown {
        /// The task that names it.
        task: String,
        /// A task or a contract.
        what: &'static str,
        /// The name.
        name: String,
    },
    /// A contract that no task, or more than one, provides.
    #[error("contract `{name}` must be provided by one task, not {count}")]
    Providers {
        /// The contract.
        name: String,
        /// How many provide it.
        count: usize,
    },
    /// A contract that no other task needs.
    #[error("no other task needs contract `{0}`")]
    Unused(String),
    /// A contract outside the code of the task that provides it.
    #[error("task `{task}` provides contract `{name}` but does not own `{item}`")]
    ContractNotOwned {
        /// The task.
        task: String,
        /// The contract.
        name: String,
        /// Where the contract is.
        item: Item,
    },
    /// A contract that is a whole file.
    #[error("contract `{0}` must name a function or a type, not a file")]
    ContractNotSymbol(String),
    /// A signature with more than names and types.
    #[error("the signature of contract `{0}` has a comment, an attribute or a text value")]
    Signature(String),
    /// Tasks that wait for each other.
    #[error("these tasks wait for each other: {}", .0.join(" > "))]
    Circle(Vec<String>),
    /// A judging test outside a test file.
    #[error("the test of task `{0}` must be in a new file in `tests/`, or ending in `tests.rs`")]
    TestPlace(String),
    /// A judging test in code that a task owns, or in another test's file.
    #[error("the test of task `{task}` is in `{item}`, which `{other}` has too")]
    TestShared {
        /// The task the test judges.
        task: String,
        /// Where the test is.
        item: Item,
        /// The other task.
        other: String,
    },
    /// A judging test whose code does not have it.
    #[error("the test code of task `{task}` has no `fn {name}`")]
    TestMissing {
        /// The task.
        task: String,
        /// The test's name.
        name: String,
    },
}

impl Plan {
    /// Everything wrong with the plan; empty when it can run.
    #[must_use]
    pub fn check(&self) -> Vec<Problem> {
        let mut problems = self.check_sizes();
        // The other checks compare tasks with each other, so only a plan of
        // a normal size gets there.
        if !problems.is_empty() {
            return problems;
        }
        problems.extend(same_names(TASKS, self.tasks.iter().map(|p| &p.id)));
        let names = self.contracts.iter().map(|c| &c.name);
        problems.extend(same_names(CONTRACTS, names));
        problems.extend(self.check_names());
        problems.extend(self.check_owners());
        problems.extend(self.check_contracts());
        problems.extend(self.check_tests());
        // Only names that exist, each once, make an order.
        if problems.is_empty() {
            problems.extend(self.circle().map(Problem::Circle));
        }
        problems
    }

    fn check_sizes(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        if self.tasks.is_empty() {
            problems.push(Problem::Empty);
        }
        let owned = self.tasks.iter().map(|p| p.owns.len()).max();
        for (what, count, limit) in [
            (TASKS, self.tasks.len(), MAX_TASKS),
            (CONTRACTS, self.contracts.len(), MAX_CONTRACTS),
            (CONVENTIONS, self.conventions.len(), MAX_CONVENTIONS),
            ("places in one task", owned.unwrap_or(0), MAX_OWNED),
        ] {
            if count > limit {
                problems.push(Problem::TooMany { what, count, limit });
            }
        }
        problems.extend(length(Part::Goal, &self.goal, MAX_TEXT_CHARS));
        for (convention, at) in self.conventions.iter().zip(1..) {
            problems.extend(length(Part::Convention(at), convention, MAX_TEXT_CHARS));
        }
        for (contract, at) in self.contracts.iter().zip(1..) {
            problems.extend(name(Part::Contract(at), &contract.name));
            let what = Part::Signature(at);
            problems.extend(length(what, &contract.signature, MAX_SIGNATURE_CHARS));
        }
        for (task, at) in self.tasks.iter().zip(1..) {
            problems.extend(name(Part::Task(at), &task.id));
            problems.extend(name(Part::Test(at), &task.test.name));
            problems.extend(length(Part::TaskGoal(at), &task.goal, MAX_TEXT_CHARS));
        }
        problems
    }

    /// Names a task gives that are not in the plan.
    fn check_names(&self) -> Vec<Problem> {
        let tasks: BTreeSet<&String> = self.tasks.iter().map(|p| &p.id).collect();
        let contracts: BTreeSet<&String> = self.contracts.iter().map(|c| &c.name).collect();
        let mut problems = Vec::new();
        for task in &self.tasks {
            let used = task.provides.iter().chain(&task.needs);
            let used = used.map(|name| ("contract", name, &contracts));
            let after = task.after.iter().map(|name| ("task", name, &tasks));
            for (what, name, known) in used.chain(after) {
                if !known.contains(name) {
                    problems.push(Problem::Unknown {
                        task: task.id.clone(),
                        what,
                        name: name.escape_default().to_string(),
                    });
                }
            }
        }
        problems
    }

    fn check_owners(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for (at, task) in self.tasks.iter().enumerate() {
            if task.owns.is_empty() {
                problems.push(Problem::OwnsNothing(task.id.clone()));
            }
            for other in &self.tasks[at + 1..] {
                if self.comes_after(task, &other.id) || self.comes_after(other, &task.id) {
                    continue;
                }
                problems.extend(shared(task, other).map(|item| Problem::Overlap {
                    first: task.id.clone(),
                    second: other.id.clone(),
                    item: item.clone(),
                }));
            }
        }
        problems
    }

    fn check_contracts(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for contract in &self.contracts {
            let name = &contract.name;
            if contract.item.symbol().is_none() {
                problems.push(Problem::ContractNotSymbol(name.clone()));
            }
            let signature = &contract.signature;
            if NOT_IN_SIGNATURES.iter().any(|bad| signature.contains(bad)) {
                problems.push(Problem::Signature(name.clone()));
            }
            let providers: Vec<&Task> = self.providers(name).collect();
            let [provider] = providers.as_slice() else {
                problems.push(Problem::Providers {
                    name: name.clone(),
                    count: providers.len(),
                });
                continue;
            };
            problems.extend(not_owned(provider, contract));
            let needs = |p: &Task| p.id != provider.id && p.needs.contains(name);
            if !self.tasks.iter().any(needs) {
                problems.push(Problem::Unused(name.clone()));
            }
        }
        problems
    }

    fn check_tests(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for (at, task) in self.tasks.iter().enumerate() {
            let test = &task.test;
            if !is_test_file(&test.file) {
                problems.push(Problem::TestPlace(task.id.clone()));
            }
            if !has_fn(&test.code, &test.name) {
                problems.push(Problem::TestMissing {
                    task: task.id.clone(),
                    name: test.name.clone(),
                });
            }
            let owns = |p: &&Task| p.owns.iter().any(|item| item.overlaps(&test.file));
            let same = |p: &&Task| p.test.file.overlaps(&test.file);
            let other = self.tasks.iter().find(owns);
            if let Some(other) = other.or_else(|| self.tasks[..at].iter().find(same)) {
                problems.push(Problem::TestShared {
                    task: task.id.clone(),
                    item: test.file.clone(),
                    other: other.id.clone(),
                });
            }
        }
        problems
    }

    /// The tasks that write contract `name`.
    fn providers<'a>(&'a self, name: &'a String) -> impl Iterator<Item = &'a Task> {
        self.tasks
            .iter()
            .filter(move |task| task.provides.contains(name))
    }

    /// Tasks that wait for each other, the first one again at the end. A
    /// task's work joins after the tasks it names in `after` and those that
    /// provide what it needs.
    fn circle(&self) -> Option<Vec<String>> {
        let waits: BTreeMap<&String, BTreeSet<&String>> = self
            .tasks
            .iter()
            .map(|task| {
                let provide = task.needs.iter().flat_map(|name| self.providers(name));
                let first = task.after.iter().chain(provide.map(|p| &p.id));
                (&task.id, first.collect())
            })
            .collect();
        let mut left = waits.clone();
        // Takes away the tasks that wait for none of those left.
        while let Some(ready) = left
            .iter()
            .find(|(_, first)| !first.iter().any(|id| left.contains_key(*id)))
            .map(|(id, _)| *id)
        {
            left.remove(ready);
        }
        // Each task left waits for another one left, so this walk comes back.
        let mut at = *left.keys().next()?;
        let mut walk: Vec<&String> = Vec::new();
        while !walk.contains(&at) {
            walk.push(at);
            at = left.get(at)?.iter().find(|id| left.contains_key(*id))?;
        }
        let circle = walk.iter().skip_while(|id| **id != at).copied();
        Some(circle.chain([at]).cloned().collect())
    }
}

fn same_names<'a>(
    what: &'static str,
    names: impl Iterator<Item = &'a String>,
) -> impl Iterator<Item = Problem> {
    let mut count: BTreeMap<&String, usize> = BTreeMap::new();
    for name in names {
        *count.entry(name).or_default() += 1;
    }
    let twice = count.into_iter().filter(|(_, count)| *count > 1);
    twice.map(move |(name, _)| Problem::SameName {
        what,
        name: name.clone(),
    })
}

fn length(what: Part, text: &str, limit: usize) -> Option<Problem> {
    let fits = !text.trim().is_empty() && text.chars().count() <= limit;
    (!fits).then_some(Problem::Length { what, limit })
}

fn name(what: Part, name: &str) -> Option<Problem> {
    let known = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let fits = (1..=MAX_NAME_CHARS).contains(&name.len()) && name.chars().all(known);
    (!fits).then_some(Problem::Name { what })
}

/// The code that both tasks own, by its narrowest name.
fn shared<'a>(task: &'a Task, other: &'a Task) -> impl Iterator<Item = &'a Item> {
    task.owns.iter().flat_map(move |mine| {
        let both = other.owns.iter().filter(move |item| mine.overlaps(item));
        both.map(move |item| if mine.contains(item) { item } else { mine })
    })
}

fn not_owned(provider: &Task, contract: &Contract) -> Option<Problem> {
    let owned = provider.owns.iter().any(|o| o.contains(&contract.item));
    (!owned).then(|| Problem::ContractNotOwned {
        task: provider.id.clone(),
        name: contract.name.clone(),
        item: contract.item.clone(),
    })
}

fn is_test_file(item: &Item) -> bool {
    let (dirs, file) = item.path().rsplit_once('/').unwrap_or(("", item.path()));
    item.symbol().is_none()
        && item.is_rust()
        && (dirs.split('/').any(|dir| dir == TESTS_DIR) || file.ends_with(TESTS_SUFFIX))
}

/// Whether `code` has a function called `name`. The run of the test is what
/// proves it; this only catches a wrong name early.
fn has_fn(code: &str, name: &str) -> bool {
    code.split("fn ")
        .skip(1)
        .filter_map(|rest| rest.trim_start().strip_prefix(name))
        .any(|rest| rest.trim_start().starts_with('('))
}
