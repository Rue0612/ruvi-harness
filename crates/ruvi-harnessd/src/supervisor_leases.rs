//! Places for agents and commands, and the session's budgets, on
//! [`Supervisor`].

use super::{RpcError, Supervisor, map_quota_error};
use crate::quotas::{LeaseKind, QuotaError};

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
        let mut state = self.lock_state()?;
        let was_ok = state.quotas.check_session_budgets().is_ok();
        let result = state
            .quotas
            .record_usage(tokens, cost_micros)
            .map_err(map_quota_error);
        drop(state);
        if was_ok && result.is_err() {
            self.agents.changes().tell();
        }
        result
    }
}
