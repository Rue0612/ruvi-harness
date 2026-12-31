//! Tasks that are tested together because one uses the other's contract
//! (`docs/collective-design.md` §3 and §5, decision `0036`).
//!
//! A task that uses a contract passes twice: with its own work alone, and
//! then with the work of the tasks that write it. If the second one fails,
//! both sides go back to work.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::brief::failed_together;
use super::contracts::Side;
use super::work::Stage;
use super::{AfterFailure, Failure, Team, TeamError};
use crate::plan::Task;

/// The commits of an agent's work on a task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Code {
    /// The user's commit it started from.
    pub head: String,
    /// Where its own work starts: `head`, with the stubs of what it uses.
    pub base: String,
    /// Where its work was when its test passed.
    pub tip: Option<String>,
    /// The tasks whose work it has to be tested with: those that write what
    /// it uses, unless `head` already had that.
    pub with: Vec<String>,
}

/// An agent that has to go on with its task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoesBack {
    /// The task.
    pub task: String,
    /// Its agent, which closed meanwhile.
    pub agent: String,
    /// What it has to hear.
    pub prompt: String,
}

/// Works to test as one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Together {
    /// The task whose test runs.
    pub task: String,
    /// Its agent.
    pub agent: String,
    /// The work to join on the user's commit, in order. The last one is that
    /// of `task`.
    pub works: Vec<Code>,
}

impl Team {
    /// The tasks that write what `task` uses, in the plan's order.
    #[must_use]
    pub fn providers(&self, task: &str) -> Vec<&Task> {
        let tasks = &self.plan.tasks;
        let needs = tasks.iter().find(|t| t.id == task).map(|t| &t.needs);
        let writes = |t: &&Task| {
            needs.is_some_and(|needs| t.id != task && needs.iter().any(|n| t.provides.contains(n)))
        };
        tasks.iter().filter(writes).collect()
    }

    /// The tasks that write what `task` uses and that the user has not
    /// accepted yet.
    #[must_use]
    pub fn unfinished_providers(&self, task: &str) -> Vec<String> {
        let open = |t: &&Task| self.work.get(&t.id).is_none_or(|work| !work.is_done());
        let providers = self.providers(task).into_iter().filter(open);
        providers.map(|t| t.id.clone()).collect()
    }

    /// Keeps the commits `agent` started `task` from.
    ///
    /// # Errors
    ///
    /// When the task is not with that agent.
    pub fn started_from(&mut self, task: &str, agent: &str, code: Code) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        work.failures_of(agent)?;
        work.code = Some(code);
        Ok(())
    }

    /// Keeps the commit where the work of `agent` on `task` is, just before
    /// its test runs.
    ///
    /// # Errors
    ///
    /// When the task is not with that agent.
    pub fn is_at(&mut self, task: &str, agent: &str, tip: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        work.failures_of(agent)?;
        if let Some(code) = &mut work.code {
            code.tip = Some(tip.to_owned());
        }
        Ok(())
    }

    /// The first task that passed alone and whose providers all passed, with
    /// the works to test as one. None while the team is paused.
    #[must_use]
    pub fn to_test_together(&self) -> Option<Together> {
        if self.paused.is_some() {
            return None;
        }
        self.plan.tasks.iter().find_map(|task| {
            let Stage::Joining { agent, .. } = &self.work.get(&task.id)?.stage else {
                return None;
            };
            let mut works = Vec::new();
            self.collect(&task.id, true, &mut BTreeSet::new(), &mut works)?;
            Some(Together {
                task: task.id.clone(),
                agent: agent.clone(),
                works,
            })
        })
    }

    /// The works that wait for the user's review, in the plan's order, each
    /// with those it has to be with. One that waits for a change in those is
    /// left out.
    #[must_use]
    pub fn reviewed(&self) -> Vec<Together> {
        let reviewed = self.plan.tasks.iter().filter_map(|task| {
            let agent = self.work.get(&task.id)?.in_review()?;
            let mut works = Vec::new();
            self.collect(&task.id, true, &mut BTreeSet::new(), &mut works)?;
            Some(Together {
                task: task.id.clone(),
                agent: agent.to_owned(),
                works,
            })
        });
        reviewed.collect()
    }

    /// Adds the work of `task` after that of the tasks it has to be with.
    /// `None` when one of them did not pass.
    fn collect(
        &self,
        task: &str,
        first: bool,
        seen: &mut BTreeSet<String>,
        works: &mut Vec<Code>,
    ) -> Option<()> {
        if !seen.insert(task.to_owned()) {
            return Some(());
        }
        let work = self.work.get(task)?;
        if !first && !matches!(work.stage, Stage::Review { .. } | Stage::Done) {
            return None;
        }
        let code = work.code.as_ref()?;
        for other in &code.with {
            self.collect(other, false, seen, works)?;
        }
        works.push(code.clone());
        Some(())
    }

    /// The test of `tested` passed on all its works: the user reviews it.
    /// Does nothing when one of the works changed meanwhile.
    pub fn passed_together(&mut self, tested: &Together) {
        if self.is_still(tested)
            && let Some(work) = self.work.get_mut(&tested.task)
        {
            work.stage = Stage::Review {
                agent: tested.agent.clone(),
            };
        }
    }

    /// The test of `tested` failed on all its works. The task goes back to
    /// its agent, which counts it as a try, and so does each task that writes
    /// what it uses, unless the user accepted it. Those don't count it: their
    /// own tests pass. Does nothing when one of the works changed meanwhile.
    pub fn failed_together(&mut self, tested: &Together, failure: Failure) {
        if !self.is_still(tested) {
            return;
        }
        let user = Side::User;
        let prompt = failed_together(&self.plan, &tested.task, &tested.task, user, &failure);
        let writers = self.unfinished_providers(&tested.task);
        for writer in writers {
            let owner = Side::Owner;
            let prompt = failed_together(&self.plan, &writer, &tested.task, owner, &failure);
            if let Some(work) = self.work.get_mut(&writer)
                && let Stage::Review { agent } = &work.stage
            {
                work.stage = Stage::Back {
                    agent: agent.clone(),
                    failures: Vec::new(),
                    prompt,
                };
                self.doubt_users(&writer);
            }
        }
        let Some(work) = self.work.get_mut(&tested.task) else {
            return;
        };
        let Stage::Joining { agent, failures } = &work.stage else {
            return;
        };
        let (agent, failures) = (agent.clone(), failures.clone());
        work.stage = Stage::Working {
            agent: agent.clone(),
            failures,
        };
        if self.failed(&tested.task, &agent, failure) == Ok(AfterFailure::TryAgain)
            && let Some(work) = self.work.get_mut(&tested.task)
            && let Stage::Working { agent, failures } = &work.stage
        {
            work.stage = Stage::Back {
                agent: agent.clone(),
                failures: failures.clone(),
                prompt,
            };
        }
    }

    /// Whether `tested` is what would be tested now.
    fn is_still(&self, tested: &Together) -> bool {
        let mut works = Vec::new();
        let agent = self.work.get(&tested.task).map(|work| &work.stage);
        matches!(agent, Some(Stage::Joining { agent, .. }) if *agent == tested.agent)
            && self
                .collect(&tested.task, true, &mut BTreeSet::new(), &mut works)
                .is_some()
            && works == tested.works
    }

    /// `task` changes again, so what was tested with it has to be tested
    /// again. What the user accepted stays accepted.
    pub(super) fn doubt_users(&mut self, task: &str) {
        let users: Vec<String> = self
            .work
            .iter()
            .filter(|(_, work)| {
                let with = work.code.as_ref().map(|code| &code.with);
                with.is_some_and(|with| with.iter().any(|id| id == task))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for user in users {
            if let Some(work) = self.work.get_mut(&user)
                && let Stage::Review { agent } = &work.stage
            {
                work.stage = Stage::Joining {
                    agent: agent.clone(),
                    failures: Vec::new(),
                };
                self.doubt_users(&user);
            }
        }
    }

    /// The agents that have to go on, in the plan's order, but for those
    /// that wait for an answer. None while the team is paused.
    #[must_use]
    pub fn going_back(&self) -> Vec<GoesBack> {
        if self.paused.is_some() {
            return Vec::new();
        }
        let back = self.plan.tasks.iter().filter_map(|task| {
            let Stage::Back { agent, prompt, .. } = &self.work.get(&task.id)?.stage else {
                return None;
            };
            if self.is_held(&task.id)
                || self.waits_for_user(&task.id)
                || self.waits_for_answers(&task.id)
            {
                return None;
            }
            Some(GoesBack {
                task: task.id.clone(),
                agent: agent.clone(),
                prompt: prompt.clone(),
            })
        });
        back.collect()
    }

    /// `agent` is open again and goes on with `task`.
    ///
    /// # Errors
    ///
    /// When it does not have to.
    pub fn went_back(&mut self, task: &str, agent: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        let Stage::Back {
            agent: its,
            failures,
            ..
        } = &work.stage
        else {
            return Err(TeamError::NotItsAgent);
        };
        if its != agent {
            return Err(TeamError::NotItsAgent);
        }
        work.stage = Stage::Working {
            agent: its.clone(),
            failures: failures.clone(),
        };
        Ok(())
    }
}
