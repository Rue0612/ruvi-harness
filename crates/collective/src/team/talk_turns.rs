//! What an agent of a team does between two turns: it reads its letters,
//! answers, waits for others or gets a contract that changed (decision
//! `0043`).

use std::collections::BTreeMap;

use super::talk::{Change, Mail, OPEN_LETTER};
use super::work::Stage;
use super::{Failure, Team, Why, Work};
use crate::plan::Contract;

/// What an agent hears that let others wait for its answer.
const UNANSWERED: &str = "another agent waits for your answer, and you gave none";
/// What an agent hears when it opens again after it waited for answers.
const ANSWERED: &str = "Go on with your task, then end your turn.";

/// What comes after a turn of an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterTurn {
    /// The test of its task runs.
    Judge,
    /// It goes on with this.
    GoOn(String),
    /// It let others wait, which counts as a try. It hears the text again.
    Unanswered(Failure, String),
    /// It closes until the user or the others answered.
    Wait,
    /// It closes for good.
    Leave(Why),
}

impl Team {
    /// Whether the agent of `task` has nothing to do before others answered.
    pub(super) fn waits_for_answers(&self, task: &str) -> bool {
        let work = self.work.get(task);
        let about = |(_, change): (&str, &Change)| change.among.contains(task);
        let owes = |(_, change): (&str, &Change)| change.waits.contains(task);
        work.is_some_and(|work| work.mail.letters.is_empty())
            && self.open_changes().any(about)
            && !self.open_changes().any(owes)
    }

    /// Whether something came for the agent of `task` that changes its work.
    pub(super) fn has_news(&self, task: &str) -> bool {
        let news = |mail: &Mail| !mail.letters.is_empty() || !mail.outdated.is_empty();
        self.work.get(task).is_some_and(|work| news(&work.mail))
    }

    /// Whether letters wait for `agent`.
    #[must_use]
    pub fn has_letters(&self, agent: &str) -> bool {
        let work = self.task_of(agent).and_then(|task| self.work.get(task));
        work.is_some_and(|work| !work.mail.letters.is_empty())
    }

    /// The letters for `agent`, which reads them now.
    pub fn take_letters(&mut self, agent: &str) -> Option<String> {
        let task = self.its_task(agent).ok()?;
        self.knows_answers(&task);
        let letters = std::mem::take(&mut self.work.get_mut(&task)?.mail.letters);
        (!letters.is_empty()).then(|| letters.join("\n\n"))
    }

    /// What comes after `agent` ended a turn on `task`.
    #[must_use]
    pub fn after_turn(&self, task: &str) -> AfterTurn {
        let Some(work) = self.work.get(task) else {
            return AfterTurn::Judge;
        };
        if let Some(why) = &work.mail.leaves {
            return AfterTurn::Leave(why.clone());
        }
        if !work.mail.letters.is_empty() {
            return AfterTurn::GoOn(OPEN_LETTER.to_owned());
        }
        // One whose answer waits for the user's yes did not leave anyone
        // waiting by itself.
        let owed = self
            .open_changes()
            .find(|(name, c)| c.waits.contains(task) && !self.asks_name(task, name));
        if let Some(question) = owed.and_then(|(contract, _)| self.question(contract)) {
            let failure = Failure {
                message: UNANSWERED.to_owned(),
                at: None,
            };
            return AfterTurn::Unanswered(failure, question);
        }
        if self.waits_for_user(task) || self.waits_for_answers(task) {
            return AfterTurn::Wait;
        }
        if work.mail.outdated.is_empty() {
            AfterTurn::Judge
        } else {
            AfterTurn::GoOn(self.what_changed(work))
        }
    }

    /// Tells an agent what changed in the contracts it uses.
    fn what_changed(&self, work: &Work) -> String {
        let changed = work.mail.outdated.keys();
        let lines = changed.filter_map(|name| {
            let Contract {
                item, signature, ..
            } = self.contract(name).ok()?;
            Some(format!("- `{item}`: {signature}"))
        });
        let lines: Vec<String> = lines.collect();
        format!(
            "What you use changed, as was agreed. The harness put the new version in your files, \
             unless your own changes there don't fit:\n{}\n\nAdapt your code to it, then end your \
             turn.",
            lines.join("\n")
        )
    }

    /// `agent` closes and waits for the answers of the user or of others. It opens again
    /// once there are some.
    pub fn park(&mut self, task: &str, agent: &str) {
        let Some(work) = self.work.get_mut(task) else {
            return;
        };
        if let Stage::Working {
            agent: its,
            failures,
        } = &work.stage
            && its == agent
        {
            work.stage = Stage::Back {
                agent: its.clone(),
                failures: failures.clone(),
                prompt: ANSWERED.to_owned(),
            };
        }
    }

    /// The contracts to bring into the files of `task`, with their versions.
    #[must_use]
    pub fn outdated(&self, task: &str) -> BTreeMap<String, u32> {
        let work = self.work.get(task);
        work.map(|work| work.mail.outdated.clone())
            .unwrap_or_default()
    }

    /// The versions in `brought` are in the files of `task`, and its own work
    /// now starts at `base`.
    pub fn brought(&mut self, task: &str, brought: &BTreeMap<String, u32>, base: String) {
        let Some(work) = self.work.get_mut(task) else {
            return;
        };
        let newer = |name: &String, version: &mut u32| brought.get(name) != Some(version);
        work.mail.outdated.retain(newer);
        if let Some(code) = &mut work.code {
            code.base = base;
        }
    }
}
