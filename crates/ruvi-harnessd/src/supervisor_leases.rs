//! Places for agents and commands, and the session's budgets, on
//! [`Supervisor`].

use serde::Deserialize;
use serde_json::{Value, json};

use super::{NOT_NOW, RpcError, RpcResult, Supervisor, map_quota_error, parse_params};
#[cfg(unix)]
use crate::agents::AgentSlot;
#[cfg(unix)]
use crate::backend::{AgentEvent, TurnReport};
use crate::quotas::{LeaseKind, QuotaError, QuotaSnapshot};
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
    /// The turn stopped, or did not start, because the plan is out.
    pub(crate) plan_is_out: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcquireParams {
    task_id: String,
    kind: LeaseKind,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseParams {
    lease_id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordUsageParams {
    tokens: u64,
    cost_micros: u64,
}

#[cfg(unix)]
/// The assistant's text for one turn, joined from its text deltas.
pub(crate) fn turn_text(report: &TurnReport) -> String {
    report
        .events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

impl Supervisor {
    pub(super) fn handle_quota_acquire(&self, params: Value) -> RpcResult {
        let req: AcquireParams = parse_params(params)?;
        let lease_id = match req.kind {
            LeaseKind::Agent => self.quotas.acquire_agent(req.task_id),
            LeaseKind::Command => self.quotas.acquire_command(req.task_id),
        }
        .map_err(map_quota_error)?;
        Ok(json!({
            "leaseId": lease_id,
            "snapshot": self.quotas.snapshot(),
        }))
    }

    pub(super) fn handle_quota_release(&self, params: Value) -> RpcResult {
        let req: ReleaseParams = parse_params(params)?;
        let kind = self.quotas.release(req.lease_id).map_err(map_quota_error)?;
        Ok(json!({
            "kind": kind,
            "snapshot": self.quotas.snapshot(),
        }))
    }

    pub(super) fn handle_quota_record(&self, params: Value) -> RpcResult {
        let req: RecordUsageParams = parse_params(params)?;
        match self.record_usage(req.tokens, req.cost_micros) {
            // It is counted, and written later.
            Ok(()) | Err((NOT_NOW, _)) => {}
            Err(err) => return Err(err),
        }
        Ok(json!({ "snapshot": self.quota_snapshot() }))
    }

    pub(crate) fn acquire_agent_lease(&self, task_id: &str) -> Result<u64, RpcError> {
        self.quotas.acquire_agent(task_id).map_err(map_quota_error)
    }

    /// A place for one more agent, or `None` while all are taken
    /// or nobody can tell.
    pub(crate) fn free_agent_lease(&self, task_id: &str) -> Result<Option<u64>, RpcError> {
        match self.quotas.acquire_agent(task_id) {
            Ok(lease_id) => Ok(Some(lease_id)),
            Err(QuotaError::AgentsExhausted { .. } | QuotaError::Busy(_)) => Ok(None),
            Err(err) => Err(map_quota_error(err)),
        }
    }

    pub(crate) fn acquire_command_lease(&self, task_id: &str) -> Result<u64, RpcError> {
        self.quotas
            .acquire_command(task_id)
            .map_err(map_quota_error)
    }

    /// Whether one more agent may run now.
    pub(crate) fn has_free_place(&self) -> bool {
        let QuotaSnapshot { limits, usage } = self.quota_snapshot();
        usage.active_agents < limits.max_global_agents
    }

    /// A place for one more command, or `None` while all are taken
    /// or nobody can tell.
    #[cfg(unix)]
    pub(crate) fn free_command_lease(&self, task_id: &str) -> Result<Option<u64>, RpcError> {
        match self.quotas.acquire_command(task_id) {
            Ok(lease_id) => Ok(Some(lease_id)),
            Err(QuotaError::CommandsExhausted { .. } | QuotaError::Busy(_)) => Ok(None),
            Err(err) => Err(map_quota_error(err)),
        }
    }

    pub(crate) fn release_lease(&self, lease_id: u64) {
        if self.quotas.release(lease_id) == Ok(LeaseKind::Agent) {
            // A task may wait for this place.
            self.agents.changes().tell();
        }
    }

    /// Measures the files of the agents here, and adds what the services of
    /// other projects told about theirs. Returns the single-pass breakdown on
    /// failure so worktree eviction can avoid repeating full scans.
    pub(crate) fn check_disk_breakdown(
        &self,
    ) -> Result<(), (QuotaError, crate::disk::MeasuredDisk)> {
        let measured = self.measure_disk();
        self.quotas
            .check_disk(measured.breakdown.total_bytes)
            .map_err(|err| (err, measured))
    }

    pub(crate) fn check_session_budgets(&self) -> Result<(), RpcError> {
        self.quotas.check_session_budgets().map_err(map_quota_error)
    }

    pub(crate) fn record_usage(&self, tokens: u64, cost_micros: u64) -> Result<(), RpcError> {
        // On disk at once, so not even a crash gives a second budget.
        let recorded = self.quotas.record_usage(tokens, cost_micros);
        recorded.map_err(map_quota_error)
    }

    pub(crate) fn budget_remaining(&self) -> BudgetRemaining {
        let QuotaSnapshot { limits, usage } = self.quota_snapshot();
        let cost = limits.max_session_cost_micros;
        BudgetRemaining {
            tokens: limits.max_session_tokens.saturating_sub(usage.tokens_used),
            cost_micros: cost.saturating_sub(usage.cost_micros_used),
        }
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
        warnings.extend(self.quotas.take_soft_warnings());
        warnings
    }
}
