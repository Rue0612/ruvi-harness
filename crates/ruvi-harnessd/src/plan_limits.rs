//! The plans of the user's providers that ran out, and what the user said to
//! do about each (decision `0075`). One plan is one agent of the config, so
//! every agent that uses it shares one question.
//!
//! `<data dir>/plan-limits.json` holds them, so a daemon that starts again
//! still knows what it may not spend. No sandbox sees the file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::private_fs::private_options;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use serde::{Deserialize, Serialize};

use crate::backend::QuotaExhaustedEvent;

/// The file, under the data directory.
const PLANS_FILE: &str = "plan-limits.json";
/// A new one, before it takes the place of the old one.
const NEW_PLANS_FILE: &str = "plan-limits.json.new";

/// Seconds after a plan renews before it is used again: the clocks of the
/// provider and of this computer differ.
const LATER_SECS: u64 = 30;

/// What the user chose for a plan that ran out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// Go on by itself once the plan renews.
    Wait,
    /// Try again now.
    Now,
    /// Go on now with usage that costs money, until the plan renews.
    Extra,
    /// Stay stopped.
    Stop,
}

impl Answer {
    /// Whether agents go on at once.
    #[must_use]
    pub const fn goes_on(self) -> bool {
        matches!(self, Self::Now | Self::Extra)
    }
}

/// A plan that ran out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// When a turn last found out, in seconds since 1970.
    since: u64,
    /// When it renews, in seconds since 1970, if the provider said.
    pub renews_at: Option<u64>,
    /// The same in the user's own time, such as `at 15:24`.
    pub renews: Option<String>,
    /// What the provider said.
    pub reason: String,
    /// The account can go on now for money.
    pub extra_usage: bool,
    /// What the user chose, once they did.
    pub answer: Option<Answer>,
    /// The goals whose teams stopped for it.
    pub goals: BTreeSet<String>,
}

impl Plan {
    /// Whether it should work again at `now`.
    #[must_use]
    pub fn has_renewed(&self, now: u64) -> bool {
        self.renews_at
            .is_some_and(|at| at.saturating_add(LATER_SECS) <= now)
    }

    /// Whether the agents that wait for it go on at `now`.
    #[must_use]
    pub fn is_due(&self, now: u64) -> bool {
        self.answer == Some(Answer::Wait) && self.has_renewed(now)
    }

    /// Whether agents may use what costs money.
    fn allows_extra(&self, now: u64) -> bool {
        self.answer == Some(Answer::Extra) && !self.has_renewed(now)
    }

    /// Whether the next turn would cost money that the user did not agree to.
    fn needs_a_yes(&self, now: u64) -> bool {
        let agreed = self.answer.is_some_and(Answer::goes_on);
        self.extra_usage && !agreed && !self.has_renewed(now)
    }
}

/// The plans by the agent of the config that uses them.
type Saved = BTreeMap<String, Plan>;

/// The plans that ran out, kept on disk.
#[derive(Clone, Debug)]
pub struct PlanLimits {
    dir: PathBuf,
    kept: Arc<Mutex<Kept>>,
}

#[derive(Debug, Default)]
struct Kept {
    saved: Saved,
    /// A thread waits for a plan to renew.
    awaited: bool,
}

impl PlanLimits {
    /// The plans under `data_dir`. A damaged file counts as none: the next
    /// turn finds out again, and asks.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        let saved = read(&data_dir.join(PLANS_FILE)).unwrap_or_else(|err| {
            eprintln!("ruvi-harnessd: the plans that ran out are not read: {err}");
            Saved::default()
        });
        Self {
            dir: data_dir.to_path_buf(),
            kept: Arc::new(Mutex::new(Kept {
                saved,
                awaited: false,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every plan that ran out.
    #[must_use]
    pub fn all(&self) -> BTreeMap<String, Plan> {
        self.lock().saved.clone()
    }

    /// Whether the agents of `agent` may use what costs money.
    #[must_use]
    pub fn allows_extra(&self, agent: &str, now: u64) -> bool {
        let kept = self.lock();
        let plan = kept.saved.get(agent);
        plan.is_some_and(|plan| plan.allows_extra(now))
    }

    /// What a turn of `agent` ends with instead of starting, when it would
    /// cost money that the user did not agree to. The user is asked again if
    /// they had chosen to stop: they just sent something.
    #[must_use]
    pub fn refusal(&self, agent: &str, now: u64) -> Option<QuotaExhaustedEvent> {
        let saved = &mut self.lock().saved;
        let plan = saved.get_mut(agent).filter(|plan| plan.needs_a_yes(now))?;
        if plan.answer == Some(Answer::Stop) {
            plan.answer = None;
            self.write(saved);
        }
        let plan = saved.get(agent)?;
        Some(QuotaExhaustedEvent {
            provider_id: agent.to_owned(),
            reason: plan.reason.clone(),
            retry_after_secs: plan.renews_at.map(|at| at.saturating_sub(now)),
            http_status: None,
            recoverable: true,
            extra_usage: true,
        })
    }

    /// The plan of `agent` ran out, as `event` tells. The turn that found out
    /// `had_extra` when it was allowed to cost money. `renews` is the time in
    /// words.
    pub fn ran_out(
        &self,
        agent: &str,
        event: &QuotaExhaustedEvent,
        (now, renews): (u64, Option<String>),
        had_extra: bool,
    ) {
        let saved = &mut self.lock().saved;
        let before = saved.get(agent).filter(|plan| !plan.has_renewed(now));
        // Other turns end after the user answered. An answer that this turn
        // already used did not help, so the user is asked again.
        let answer = before
            .and_then(|plan| plan.answer)
            .filter(|answer| match answer {
                Answer::Wait => event.retry_after_secs.is_some(),
                Answer::Extra => !had_extra,
                Answer::Now | Answer::Stop => false,
            });
        let goals = saved.get(agent).map(|plan| plan.goals.clone());
        let plan = Plan {
            since: now,
            renews_at: event.retry_after_secs.map(|secs| now.saturating_add(secs)),
            renews,
            reason: event.reason.clone(),
            // Without its end a yes would never stop to count.
            extra_usage: event.extra_usage && event.retry_after_secs.is_some(),
            answer,
            goals: goals.unwrap_or_default(),
        };
        saved.insert(agent.to_owned(), plan);
        self.write(saved);
    }

    /// A turn of `agent` that `began` then worked, so its plan is not out any
    /// more. A turn that began earlier only used up what was left, and a yes
    /// to pay stays until the plan renews.
    pub fn worked(&self, agent: &str, began: u64, now: u64) {
        let saved = &mut self.lock().saved;
        let works = |plan: &Plan| {
            let newer = plan.answer == Some(Answer::Now) || began > plan.since;
            newer && plan.goals.is_empty() && !plan.allows_extra(now)
        };
        if saved.get(agent).is_some_and(works) {
            saved.remove(agent);
            self.write(saved);
        }
    }

    /// The team of `goal` stopped because the plan of `agent` is out. Returns
    /// whether it stays so: the user may have answered meanwhile.
    #[must_use]
    pub fn holds(&self, agent: &str, goal: &str) -> bool {
        let saved = &mut self.lock().saved;
        let out = |plan: &&mut Plan| !plan.answer.is_some_and(Answer::goes_on);
        let Some(plan) = saved.get_mut(agent).filter(out) else {
            return false;
        };
        if plan.goals.insert(goal.to_owned()) {
            self.write(saved);
        }
        true
    }

    /// The user chose `answer` for the plan of `agent`. Returns the goals that
    /// go on with it.
    ///
    /// # Errors
    ///
    /// Why the plan can't be answered like that.
    pub fn answer(
        &self,
        agent: &str,
        answer: Answer,
        now: u64,
    ) -> Result<BTreeSet<String>, &'static str> {
        let saved = &mut self.lock().saved;
        let plan = saved
            .get_mut(agent)
            .ok_or("that plan doesn't wait for an answer any more")?;
        match answer {
            Answer::Wait if plan.renews_at.is_none() => {
                return Err("nobody knows when that plan renews");
            }
            Answer::Extra if !plan.extra_usage => return Err("that plan has no extra usage"),
            Answer::Now if plan.extra_usage && !plan.has_renewed(now) => {
                return Err("going on now costs money: choose extra usage");
            }
            _ => {}
        }
        plan.answer = Some(answer);
        let goals = if answer.goes_on() {
            std::mem::take(&mut plan.goals)
        } else {
            BTreeSet::new()
        };
        self.write(saved);
        Ok(goals)
    }

    /// The plans that agents wait for and that renewed by `now`, answered with
    /// [`Answer::Now`]. Returns each with its goals.
    #[must_use]
    pub fn renewed(&self, now: u64) -> Vec<(String, BTreeSet<String>)> {
        let saved = &mut self.lock().saved;
        let mut renewed = Vec::new();
        for (agent, plan) in saved.iter_mut() {
            if plan.is_due(now) {
                plan.answer = Some(Answer::Now);
                renewed.push((agent.clone(), std::mem::take(&mut plan.goals)));
            }
        }
        if !renewed.is_empty() {
            self.write(saved);
        }
        renewed
    }

    /// Whether the caller has to wait for the plans that agents wait for:
    /// nobody does yet.
    #[must_use]
    pub fn start_awaiting(&self) -> bool {
        let mut kept = self.lock();
        let starts = !kept.awaited && are_awaited(&kept.saved);
        kept.awaited |= starts;
        starts
    }

    /// Whether there is still a plan to wait for. Otherwise the caller waits
    /// no more.
    #[must_use]
    pub fn keep_awaiting(&self) -> bool {
        let mut kept = self.lock();
        kept.awaited = are_awaited(&kept.saved);
        kept.awaited
    }

    /// Keeps `saved` for a daemon that starts again. This one goes on without
    /// the file.
    fn write(&self, saved: &Saved) {
        if let Err(err) = write(&self.dir, saved) {
            eprintln!("ruvi-harnessd: the plans that ran out are not saved: {err}");
        }
    }
}

fn are_awaited(saved: &Saved) -> bool {
    let mut plans = saved.values();
    plans.any(|plan| plan.answer == Some(Answer::Wait))
}

fn read(path: &Path) -> io::Result<Saved> {
    match fs::read(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        bytes => Ok(serde_json::from_slice(&bytes?)?),
    }
}

/// Writes the file whole or not at all.
fn write(dir: &Path, saved: &Saved) -> io::Result<()> {
    ensure_private_dir(dir)?;
    let new = dir.join(NEW_PLANS_FILE);
    let mut options = private_options();
    let mut file = options.create(true).write(true).truncate(true).open(&new)?;
    file.write_all(&serde_json::to_vec(saved)?)?;
    file.sync_all()?;
    fs::rename(new, dir.join(PLANS_FILE))
}

#[cfg(test)]
#[path = "plan_limits_tests.rs"]
mod tests;
