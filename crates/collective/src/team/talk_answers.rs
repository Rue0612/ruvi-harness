//! What the harness answers an agent of a team without asking anyone, and
//! how an agent gives up its task or the work it got (decision `0043`).

use serde::{Deserialize, Serialize};

use super::talk::TOOL_TEAM_FORM;
use super::{TaskState, Team, Why, Work};
use crate::plan::{Item, Task};

/// Most times the owner of a contract may ask to change it.
pub(super) const MAX_PROPOSALS: u32 = 2;

/// Why a form is refused. Its agent reads this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FormError {
    /// The agent has no task.
    #[error("you have no task of a team now")]
    NoTask,
    /// No such contract.
    #[error("the plan has no such contract")]
    NoContract,
    /// No such test.
    #[error("the plan has no such test")]
    NoTest,
    /// Neither a contract nor a place in the code.
    #[error("name a contract of the plan, or a place in the code such as `src/a.rs::Store::save`")]
    NoItem,
    /// Someone else provides the contract.
    #[error("only the task that writes a contract can ask to change it")]
    NotYours,
    /// It waits for answers already.
    #[error("a change of this contract already waits for answers. End your turn to wait for them")]
    Waiting,
    /// Too many changes.
    #[error(
        "this contract can't change any more: {MAX_PROPOSALS} changes were asked. Keep it as it is"
    )]
    NoMoreChanges,
    /// Work the user accepted uses it.
    #[error("the user accepted work that uses this contract, so it stays as it is")]
    InUse,
    /// Nothing to answer.
    #[error("nobody waits for your answer on this contract")]
    NotAsked,
    /// A second counter-proposal.
    #[error(
        "this is a counter-proposal already: accept it, or refuse it with the test that would fail"
    )]
    OnlyOneCounter,
    /// Not work it started on.
    #[error("no accepted work of that task was handed to you")]
    NotHandedOver,
    /// More forms than an agent may send.
    #[error("you sent too many forms, so this one is dropped. Go on with your task")]
    TooMany,
}

/// Why an agent asks for help.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelpReason {
    /// The task can't be done with a contract as it is.
    ContractDoesNotFit,
    /// Its test can't pass.
    TestCannotPass,
    /// It has to change code of another task.
    NeedsOtherCode,
    /// It does not know how to go on.
    Lost,
}

/// What an agent may ask. The harness answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Whether a contract is written.
    Ready(String),
    /// Which task has a contract or a place in the code.
    WhoOwns(String),
    /// Whether a judging test fails.
    TestFails(String),
}

impl Team {
    /// Answers a question from what the harness knows. The words are fixed or
    /// the plan's.
    ///
    /// # Errors
    ///
    /// When it asks about something the plan does not have.
    pub fn ask(&self, agent: &str, question: &Question) -> Result<String, FormError> {
        self.its_task(agent)?;
        let passed = |task: &Task| {
            let state = self.state(&task.id);
            matches!(state, Some(TaskState::Joining | TaskState::NeedsReview))
        };
        let done = |task: &Task| self.state(&task.id) == Some(TaskState::Done);
        match question {
            Question::Ready(name) => {
                let name = &self.contract(name)?.name;
                let mut tasks = self.plan.tasks.iter();
                let owner = tasks.find(|t| t.provides.contains(name));
                let owner = owner.ok_or(FormError::NoContract)?;
                Ok(if done(owner) {
                    "Yes: the user accepted it."
                } else if passed(owner) {
                    "Yes: its own test passes. The code reaches you once the user accepts it."
                } else {
                    "No: it is not written yet. Work with its signature."
                }
                .to_owned())
            }
            Question::WhoOwns(what) => {
                let item = match self.contract(what) {
                    Ok(contract) => contract.item.clone(),
                    Err(_) => Item::parse(what).map_err(|_| FormError::NoItem)?,
                };
                let owns = |t: &&Task| t.owns.iter().any(|its| its.contains(&item));
                let owners = self.plan.tasks.iter().filter(owns);
                let owners: Vec<String> = owners.map(|t| format!("`{}`", t.id)).collect();
                Ok(match owners.as_slice() {
                    [] => "No task of the plan owns it.".to_owned(),
                    [one] => format!("Task {one} owns it."),
                    all => format!("Tasks {} own it, one after the other.", all.join(", ")),
                })
            }
            Question::TestFails(test) => {
                let mut tasks = self.plan.tasks.iter();
                let task = tasks.find(|t| t.test.name == *test);
                let task = task.ok_or(FormError::NoTest)?;
                let tries = self.work.get(&task.id).map_or(0, Work::tries);
                Ok(if done(task) || passed(task) {
                    "No: it passed the last time the harness ran it."
                } else if tries > 0 {
                    "Yes: it failed the last time the harness ran it."
                } else {
                    "The harness has not run it yet."
                }
                .to_owned())
            }
        }
    }

    /// `agent` gives up its task: it closes when its turn ends, and another
    /// one starts on the task.
    ///
    /// # Errors
    ///
    /// When it has no task.
    pub fn help(&mut self, agent: &str, reason: HelpReason) -> Result<&'static str, FormError> {
        self.leave(agent, Why::AskedForHelp(reason))
    }

    /// `agent` can't build on the accepted work of `from`, since `test`
    /// fails. Only the user can change what they accepted, so they decide.
    ///
    /// # Errors
    ///
    /// When it did not get that work, or there is no such test.
    pub fn refuse_work(
        &mut self,
        agent: &str,
        from: &str,
        test: &str,
    ) -> Result<&'static str, FormError> {
        let task = self.its_task(agent)?;
        if !self.handed_to(&task).iter().any(|t| t.id == from) {
            return Err(FormError::NotHandedOver);
        }
        if !self.is_test(test) {
            return Err(FormError::NoTest);
        }
        let why = Why::RefusedWork {
            task: from.to_owned(),
            test: test.to_owned(),
        };
        self.leave(agent, why)
    }

    fn leave(&mut self, agent: &str, why: Why) -> Result<&'static str, FormError> {
        let task = self.its_task(agent)?;
        let work = self.work.get_mut(&task).ok_or(FormError::NoTask)?;
        work.mail.leaves = Some(why);
        Ok("Noted. End your turn now: the harness closes you, and your work is kept.")
    }

    /// The accepted tasks whose work `task` builds on.
    fn handed_to(&self, task: &str) -> Vec<&Task> {
        let writers = self.providers(task);
        let after = self.plan.task(task).map(|t| t.after.as_slice());
        let after = after.unwrap_or_default();
        let given = |t: &&Task| after.contains(&t.id) || writers.iter().any(|w| w.id == t.id);
        let done = |t: &&Task| self.work.get(&t.id).is_some_and(Work::is_done);
        self.plan.tasks.iter().filter(given).filter(done).collect()
    }

    /// Hands the accepted work that `task` builds on to its new agent, or
    /// `None` when there is none.
    #[must_use]
    pub fn handed_over(&self, task: &str) -> Option<String> {
        let lines: Vec<String> = self
            .handed_to(task)
            .into_iter()
            .map(|t| {
                let versions = t.provides.iter().map(|name| {
                    let version = self.version(name);
                    format!(", with `{name}` version {version}")
                });
                let versions: String = versions.collect();
                format!("- task `{}`{versions}: test `{}` passes", t.id, t.test.name)
            })
            .collect();
        (!lines.is_empty()).then(|| {
            format!(
                "\n\nThis work is done, the user accepted it, and it is in your files:\n{}\nIf you \
                 can't build on it because a test fails, say so with `{TOOL_TEAM_FORM}` \
                 (`refuse_work`).",
                lines.join("\n")
            )
        })
    }
}
