//! How much is left of the plans of the user's providers, as `plan/left`
//! answers it (decision `0158`). Nothing of it is saved.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::backend::plan_usage::PlanUsage;
use crate::hidden_chars::show_hidden;

/// How long an answer is given again. A provider may refuse to be asked often.
const FRESH: Duration = Duration::from_secs(60);
/// Most limits of one plan that are shown.
const MAX_LIMITS: usize = 6;
/// Most characters of a name that a driver gives.
const MAX_NAME_CHARS: usize = 24;
/// All of a limit.
const FULL: u8 = 100;

/// What is left of one plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanLeft {
    /// The agent of the config that uses it.
    pub agent: String,
    /// Its name, which the driver gives.
    pub name: String,
    /// When the provider said it, in the user's own time, such as `18:40`.
    pub as_of: Option<String>,
    /// Its limits. Empty when the provider didn't say.
    pub limits: Vec<LimitLeft>,
}

/// What is left of one limit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitLeft {
    /// Its name, which the driver gives.
    pub name: String,
    /// How much of it is left.
    pub left_percent: u8,
    /// When it starts again, in the user's own time, such as `at 21:40`.
    pub renews: Option<String>,
}

impl PlanLeft {
    /// What is left of `plan` at `now`. `renews` writes a later time.
    pub(crate) fn of(
        agent: &str,
        plan: &PlanUsage,
        (now, as_of): (u64, Option<String>),
        renews: impl Fn(u64) -> String,
    ) -> Self {
        // One that started again since has a number nobody knows.
        let known = plan
            .limits
            .iter()
            .filter(|limit| limit.renews_at.is_none_or(|at| at > now));
        let limits = known.take(MAX_LIMITS).map(|limit| LimitLeft {
            name: short(&limit.name),
            left_percent: FULL.saturating_sub(limit.used_percent),
            renews: limit.renews_at.map(&renews),
        });
        Self {
            agent: agent.to_owned(),
            name: short(&plan.name),
            as_of,
            limits: limits.collect(),
        }
    }
}

fn short(name: &str) -> String {
    show_hidden(name).chars().take(MAX_NAME_CHARS).collect()
}

/// The last answer, and when it came.
type Last = Option<(Instant, Vec<PlanLeft>)>;

/// The last answer, for whoever asks soon after. Who holds it asks, so the
/// providers are asked once at a time.
#[derive(Clone, Debug, Default)]
pub(crate) struct LastPlans(Arc<Mutex<Last>>);

impl LastPlans {
    /// The plans that are left, from `ask` when the last answer is old.
    pub(crate) fn get(&self, ask: impl FnOnce() -> Vec<PlanLeft>) -> Vec<PlanLeft> {
        let mut last: MutexGuard<'_, Last> = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, plans)) = last.as_ref()
            && at.elapsed() < FRESH
        {
            return plans.clone();
        }
        let plans = ask();
        *last = Some((Instant::now(), plans.clone()));
        plans
    }

    /// Forgets it: another login may have another plan.
    pub(crate) fn forget(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::plan_usage::PlanLimit;

    const NOW: u64 = 1000;

    fn limit(name: &str, used_percent: u8, renews_at: Option<u64>) -> PlanLimit {
        PlanLimit {
            name: name.to_owned(),
            used_percent,
            renews_at,
        }
    }

    fn left(limits: Vec<PlanLimit>) -> PlanLeft {
        let plan = PlanUsage {
            name: "Big plan".to_owned(),
            limits,
        };
        PlanLeft::of("acme", &plan, (NOW, None), |at| format!("at {at}"))
    }

    #[test]
    fn tells_what_is_left_and_when_it_renews() {
        let plan = left(vec![
            limit("Day", 38, Some(NOW + 1)),
            limit("Week", 255, None),
        ]);
        let told: Vec<_> = plan
            .limits
            .iter()
            .map(|limit| (limit.left_percent, limit.renews.as_deref()))
            .collect();
        assert_eq!(told, [(62, Some("at 1001")), (0, None)]);
    }

    /// Its old number would say that nothing is left.
    #[test]
    fn a_limit_that_renewed_is_left_out() {
        assert_eq!(left(vec![limit("Day", 100, Some(NOW))]).limits, []);
    }

    #[test]
    fn a_driver_cannot_fill_the_window() {
        let long = "x".repeat(99);
        let plan = left(vec![limit(&long, 1, None); 99]);
        assert_eq!(plan.limits.len(), MAX_LIMITS);
        assert_eq!(plan.limits[0].name.len(), MAX_NAME_CHARS);
    }

    #[test]
    fn who_asks_soon_after_gets_the_same_answer() {
        let last = LastPlans::default();
        let first = vec![left(Vec::new())];
        assert_eq!(last.get(|| first.clone()), first);
        assert_eq!(last.get(|| panic!("asked again")), first);
        last.forget();
        assert_eq!(last.get(Vec::new), []);
    }
}
