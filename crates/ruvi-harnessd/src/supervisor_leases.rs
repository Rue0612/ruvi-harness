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
    /// The image files the turn made or changed.
    pub(crate) images: Vec<std::path::PathBuf>,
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

    /// A place for one more command, or `None` while all are taken.
    #[cfg(unix)]
    pub(crate) fn free_command_lease(&self, task_id: &str) -> Result<Option<u64>, RpcError> {
        match self.lock_state()?.quotas.acquire_command(task_id) {
            Ok(lease_id) => Ok(Some(lease_id)),
            Err(QuotaError::CommandsExhausted { .. }) => Ok(None),
            Err(err) => Err(map_quota_error(err)),
        }
    }

    pub(crate) fn release_lease(&self, lease_id: u64) {
        let released = self.lock_state().map(|mut s| s.quotas.release(lease_id));
        if let Ok(Ok(LeaseKind::Agent)) = released {
            // A task may wait for this place.
            self.agents.changes().tell();
        }
    }

    /// Measures the files of the agents here, and adds what the services of
    /// other projects told about theirs.
    pub(crate) fn check_disk(&self) -> Result<(), RpcError> {
        let used = self.own_disk();
        let checked = self.lock_state()?.quotas.check_disk(used);
        checked.map_err(map_quota_error)
    }

    /// Writes what was spent and could not be written before.
    pub(crate) fn keep_spend(&self) {
        if let Ok(state) = self.lock_state() {
            state.quotas.keep_spend();
        }
    }

    pub(crate) fn check_session_budgets(&self) -> Result<(), RpcError> {
        self.lock_state()?
            .quotas
            .check_session_budgets()
            .map_err(map_quota_error)
    }

    pub(crate) fn record_usage(&self, tokens: u64, cost_micros: u64) -> Result<(), RpcError> {
        // On disk at once, so not even a crash gives a second budget.
        let recorded = self.lock_state()?.quotas.record_usage(tokens, cost_micros);
        recorded.map_err(map_quota_error)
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

    /// The hard quota problems to report after a turn.
    #[cfg(unix)]
    pub(crate) fn turn_quota_problem(&self, agent_problem: Option<String>) -> Option<String> {
        let global_problem = self.check_session_budgets().err().map(|(_, msg)| msg);
        let problems: Vec<String> = agent_problem.into_iter().chain(global_problem).collect();
        (!problems.is_empty()).then(|| problems.join("; "))
    }

    /// The 80% warnings not told yet. Each is given once, so only a caller that
    /// shows it may take it: review and team turns leave it for the next prompt.
    #[cfg(unix)]
    pub(crate) fn take_soft_warnings(&self, slot: &AgentSlot) -> Vec<String> {
        let mut warnings = slot.spend().take_soft_warnings();
        if let Ok(mut state) = self.lock_state() {
            warnings.extend(state.quotas.take_soft_warnings());
        }
        warnings
    }
}
