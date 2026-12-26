//! Places for agents and commands, and the session's budgets, on
//! [`Supervisor`].

use super::{RpcError, Supervisor, map_quota_error};
#[cfg(unix)]
use crate::agents::AgentSlot;
#[cfg(unix)]
use crate::backend::TurnReport;
use crate::quotas::{LeaseKind, QuotaError};
#[cfg(unix)]
use crate::spend::TurnUsage;
use crate::spend_format::BudgetRemaining;

/// Result of one executed agent turn.
#[cfg(unix)]
pub(crate) struct TurnOutcome {
    pub(crate) report: TurnReport,
    pub(crate) usage: TurnUsage,
    pub(crate) quota_problem: Option<String>,
    pub(crate) quota_warnings: Vec<String>,
}

impl Supervisor {
    pub(crate) fn acquire_agent_lease(&self, task_id: &str) -> Result<u64, RpcError> {
        self.lock_state()?
            .quotas
            .acquire_agent(task_id)
            .map_err(map_quota_error)
    }

    /// A place for one more agent, or `None` while all are taken.
    pub(crate) fn free_agent_lease(&self, task_id: &str) -> Result<Option<u64>, RpcError> {
        match self.lock_state()?.quotas.acquire_agent(task_id) {
            Ok(lease_id) => Ok(Some(lease_id)),
            Err(QuotaError::AgentsExhausted { .. }) => Ok(None),
            Err(err) => Err(map_quota_error(err)),
        }
    }

    pub(crate) fn acquire_command_lease(&self, task_id: &str) -> Result<u64, RpcError> {
        self.lock_state()?
            .quotas
            .acquire_command(task_id)
            .map_err(map_quota_error)
    }

    pub(crate) fn release_lease(&self, lease_id: u64) {
        let released = self.lock_state().map(|mut s| s.quotas.release(lease_id));
        if let Ok(Ok(LeaseKind::Agent)) = released {
            // A task may wait for this place.
            self.agents.changes().tell();
        }
    }

    pub(crate) fn check_session_budgets(&self) -> Result<(), RpcError> {
        self.lock_state()?
            .quotas
            .check_session_budgets()
            .map_err(map_quota_error)
    }

    pub(crate) fn record_usage(&self, tokens: u64, cost_micros: u64) -> Result<(), RpcError> {
        self.lock_state()?
            .quotas
            .record_usage(tokens, cost_micros)
            .map_err(map_quota_error)
    }

    pub(crate) fn take_quota_warnings(&self) -> Vec<String> {
        self.lock_state()
            .map(|mut s| s.quotas.take_soft_warnings())
            .unwrap_or_default()
    }

    pub(crate) fn budget_remaining(&self) -> Option<BudgetRemaining> {
        self.quota_snapshot().map(|snap| BudgetRemaining {
            tokens: snap
                .limits
                .max_session_tokens
                .saturating_sub(snap.usage.tokens_used),
            cost_micros: snap
                .limits
                .max_session_cost_micros
                .saturating_sub(snap.usage.cost_micros_used),
        })
    }

    /// Collects hard quota problems and one-time 80% soft warnings after a turn.
    #[cfg(unix)]
    pub(crate) fn finish_turn_spend(
        &self,
        slot: &AgentSlot,
        agent_problem: Option<String>,
    ) -> (Option<String>, Vec<String>) {
        let global_problem = self.check_session_budgets().err().map(|(_, msg)| msg);
        let problems: Vec<String> = agent_problem.into_iter().chain(global_problem).collect();
        let quota_problem = (!problems.is_empty()).then(|| problems.join("; "));
        let mut quota_warnings = slot.spend().take_soft_warnings();
        quota_warnings.extend(self.take_quota_warnings());
        (quota_problem, quota_warnings)
    }
}
