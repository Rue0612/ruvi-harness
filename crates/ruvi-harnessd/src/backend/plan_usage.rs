//! How much of the user's plan is used, as a driver tells it.

use serde::{Deserialize, Serialize};

/// A plan of the user's provider. Its names come from the driver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanUsage {
    /// The plan's name.
    pub name: String,
    /// What is known of its limits, in the order to show. Empty when the
    /// provider didn't say.
    pub limits: Vec<PlanLimit>,
}

/// One limit of a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanLimit {
    /// The limit's name, such as how long it lasts.
    pub name: String,
    /// How much of it is used.
    pub used_percent: u8,
    /// When it starts again, in seconds since 1970.
    pub renews_at: Option<u64>,
}

/// The answer to `driver/plan_usage`: `None` for a login without a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanUsageAnswer {
    /// The plan.
    pub plan: Option<PlanUsage>,
}
