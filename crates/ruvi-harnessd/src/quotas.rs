//! Global cross-project execution quotas owned by `ruvi-harnessd` (Zone B,
//! Ruvi ADR 0015).
//!
//! Repository-local files can never widen or bypass these limits. Quotas track
//! concurrent agents, concurrent Zone C console commands, disk budget, session
//! tokens, and estimated session cost (in USD microdollars) across all tasks
//! and projects.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::limits::Figure;
use crate::spend_format::{format_tokens, format_usd, reached_soft_warning};

/// Default maximum concurrent agents across all projects and sessions.
pub const DEFAULT_MAX_GLOBAL_AGENTS: usize = 4;
/// Default maximum concurrent Zone C console commands across all projects.
pub const DEFAULT_MAX_GLOBAL_COMMANDS: usize = 4;
/// Default aggregate disk budget for harness worktrees and temporary caches
/// (10 GiB).
pub const DEFAULT_MAX_DISK_BYTES: u64 = 10 * 1024 * 1024 * 1024;
/// Default session token circuit-breaker cap across all active tasks.
pub const DEFAULT_MAX_SESSION_TOKENS: u64 = 2_000_000;
/// Default session cost circuit-breaker cap in microdollars ($25.00 USD).
pub const DEFAULT_MAX_SESSION_COST_MICROS: u64 = 25_000_000;

/// Global cross-project execution quotas owned exclusively by `ruvi-harnessd`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalQuotas {
    /// Maximum concurrent agents allowed across all projects and clients.
    pub max_global_agents: usize,
    /// Maximum concurrent console commands allowed across all projects.
    pub max_global_commands: usize,
    /// Maximum aggregate disk usage allowed in bytes.
    pub max_disk_bytes: u64,
    /// Maximum total session tokens before pausing new agent work.
    pub max_session_tokens: u64,
    /// Maximum total session cost in USD microdollars ($1 = `1_000_000`).
    pub max_session_cost_micros: u64,
}

impl Default for GlobalQuotas {
    fn default() -> Self {
        Self {
            max_global_agents: DEFAULT_MAX_GLOBAL_AGENTS,
            max_global_commands: DEFAULT_MAX_GLOBAL_COMMANDS,
            max_disk_bytes: DEFAULT_MAX_DISK_BYTES,
            max_session_tokens: DEFAULT_MAX_SESSION_TOKENS,
            max_session_cost_micros: DEFAULT_MAX_SESSION_COST_MICROS,
        }
    }
}

/// Kind of concurrency slot granted by [`QuotaEnforcer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseKind {
    /// Active Zone A agent/driver execution slot.
    Agent,
    /// Active Zone C console command slot.
    Command,
}

/// Failure acquiring or updating a global execution quota (always fail-closed).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QuotaError {
    /// Global concurrent agent cap reached.
    #[error("global agent quota exhausted ({active}/{limit} active)")]
    AgentsExhausted {
        /// Currently active agent leases.
        active: usize,
        /// Configured cap.
        limit: usize,
    },
    /// Global concurrent console command cap reached.
    #[error("global console command quota exhausted ({active}/{limit} active)")]
    CommandsExhausted {
        /// Currently active command leases.
        active: usize,
        /// Configured cap.
        limit: usize,
    },
    /// Disk usage or projected allocation exceeds the global cap.
    #[error(
        "global disk budget exceeded ({used_bytes} used + {requested_bytes} requested > {limit_bytes} limit)"
    )]
    DiskBudgetExceeded {
        /// Observed bytes currently used.
        used_bytes: u64,
        /// Additional bytes requested.
        requested_bytes: u64,
        /// Configured cap.
        limit_bytes: u64,
    },
    /// Aggregate token circuit-breaker has tripped.
    #[error(
        "session token budget exceeded ({} of {} tokens); raise the limit of all agents in the spending limits",
        format_tokens(*.used),
        format_tokens(*.limit)
    )]
    TokenBudgetExceeded {
        /// Accumulated session tokens.
        used: u64,
        /// Configured cap.
        limit: u64,
    },
    /// Aggregate cost circuit-breaker has tripped.
    #[error(
        "session cost budget exceeded ({} of {}); raise the limit of all agents in the spending limits",
        format_usd(*.used_micros),
        format_usd(*.limit_micros)
    )]
    CostBudgetExceeded {
        /// Accumulated session cost in microdollars.
        used_micros: u64,
        /// Configured cap in microdollars.
        limit_micros: u64,
    },
    /// Lease id is invalid or already released.
    #[error("unknown or already released quota lease {0}")]
    UnknownLease(u64),
}

/// Point-in-time resource consumption counters across all tasks and projects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaUsage {
    /// Number of currently leased active agents.
    pub active_agents: usize,
    /// Number of currently leased active Zone C commands.
    pub active_commands: usize,
    /// Current tracked disk usage, in bytes.
    pub disk_bytes_used: u64,
    /// Cumulative tokens recorded since the first use of the day.
    pub tokens_used: u64,
    /// Cumulative cost recorded since the first use of the day (USD microdollars).
    pub cost_micros_used: u64,
}

/// Combined quota limits and live consumption snapshot returned in status RPCs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaSnapshot {
    /// Enforced limits.
    pub limits: GlobalQuotas,
    /// Current consumption.
    pub usage: QuotaUsage,
}

/// Stateful cross-project quota enforcer and circuit breaker.
#[derive(Clone, Debug)]
pub struct QuotaEnforcer {
    limits: GlobalQuotas,
    next_lease_id: u64,
    leases: BTreeMap<u64, (LeaseKind, String)>,
    disk_bytes_used: u64,
    tokens_used: u64,
    cost_micros_used: u64,
    token_warning_emitted: bool,
    cost_warning_emitted: bool,
}

impl QuotaEnforcer {
    /// Creates an enforcer starting at zero usage with `limits`.
    #[must_use]
    pub const fn new(limits: GlobalQuotas) -> Self {
        Self {
            limits,
            next_lease_id: 1,
            leases: BTreeMap::new(),
            disk_bytes_used: 0,
            tokens_used: 0,
            cost_micros_used: 0,
            token_warning_emitted: false,
            cost_warning_emitted: false,
        }
    }

    /// Configured limits enforced by this instance.
    #[must_use]
    pub const fn limits(&self) -> GlobalQuotas {
        self.limits
    }

    /// Snapshot of current limits and live consumption counters.
    #[must_use]
    pub fn snapshot(&self) -> QuotaSnapshot {
        let active_agents = self.count_kind(LeaseKind::Agent);
        let active_commands = self.count_kind(LeaseKind::Command);
        QuotaSnapshot {
            limits: self.limits,
            usage: QuotaUsage {
                active_agents,
                active_commands,
                disk_bytes_used: self.disk_bytes_used,
                tokens_used: self.tokens_used,
                cost_micros_used: self.cost_micros_used,
            },
        }
    }

    /// Acquires one global agent execution lease for `task_id`, failing closed
    /// when token, cost, disk, or agent concurrency caps are exhausted.
    pub fn acquire_agent(&mut self, task_id: impl Into<String>) -> Result<u64, QuotaError> {
        self.check_session_budgets()?;
        self.check_disk_headroom()?;
        let active = self.count_kind(LeaseKind::Agent);
        if active >= self.limits.max_global_agents {
            return Err(QuotaError::AgentsExhausted {
                active,
                limit: self.limits.max_global_agents,
            });
        }
        Ok(self.allocate_lease(LeaseKind::Agent, task_id.into()))
    }

    /// Acquires one global Zone C console command lease for `task_id`, failing
    /// closed when disk or command concurrency caps are exhausted.
    pub fn acquire_command(&mut self, task_id: impl Into<String>) -> Result<u64, QuotaError> {
        self.check_disk_headroom()?;
        let active = self.count_kind(LeaseKind::Command);
        if active >= self.limits.max_global_commands {
            return Err(QuotaError::CommandsExhausted {
                active,
                limit: self.limits.max_global_commands,
            });
        }
        Ok(self.allocate_lease(LeaseKind::Command, task_id.into()))
    }

    /// Releases a previously acquired lease, freeing its concurrency slot.
    pub fn release(&mut self, lease_id: u64) -> Result<LeaseKind, QuotaError> {
        self.leases
            .remove(&lease_id)
            .map(|(kind, _)| kind)
            .ok_or(QuotaError::UnknownLease(lease_id))
    }

    /// Releases every active lease owned by `task_id`, returning how many were
    /// freed.
    pub fn release_for_task(&mut self, task_id: &str) -> usize {
        let before = self.leases.len();
        self.leases.retain(|_, (_, owner)| owner != task_id);
        before.saturating_sub(self.leases.len())
    }

    /// Updates observed disk usage in bytes across managed worktrees/caches.
    pub fn set_disk_usage(&mut self, bytes: u64) {
        self.disk_bytes_used = bytes;
    }

    /// Checks whether reserving `additional_bytes` fits inside the global disk
    /// budget.
    pub fn check_disk_allocation(&self, additional_bytes: u64) -> Result<(), QuotaError> {
        let projected = self.disk_bytes_used.saturating_add(additional_bytes);
        if (additional_bytes == 0 && self.limits.max_disk_bytes == 0)
            || projected > self.limits.max_disk_bytes
        {
            return Err(QuotaError::DiskBudgetExceeded {
                used_bytes: self.disk_bytes_used,
                requested_bytes: additional_bytes,
                limit_bytes: self.limits.max_disk_bytes,
            });
        }
        Ok(())
    }

    /// Accumulates token and cost consumption and trips the session circuit
    /// breaker once either limit is reached or exceeded.
    pub fn record_usage(&mut self, tokens: u64, cost_micros: u64) -> Result<(), QuotaError> {
        self.tokens_used = self.tokens_used.saturating_add(tokens);
        self.cost_micros_used = self.cost_micros_used.saturating_add(cost_micros);
        self.check_session_budgets()
    }

    /// Goes on from what was counted before. The warnings are told again.
    pub const fn set_usage(&mut self, tokens: u64, cost_micros: u64) {
        self.tokens_used = tokens;
        self.cost_micros_used = cost_micros;
        self.token_warning_emitted = false;
        self.cost_warning_emitted = false;
    }

    /// Emits one-time soft warnings when session token or cost usage reaches
    /// 80% of its configured limit without tripping the hard cap.
    pub fn take_soft_warnings(&mut self) -> Vec<String> {
        if self.check_session_budgets().is_err() {
            return Vec::new();
        }
        let mut warnings = Vec::new();
        if !self.token_warning_emitted
            && reached_soft_warning(self.tokens_used, self.limits.max_session_tokens)
        {
            self.token_warning_emitted = true;
            warnings.push(format!(
                "All agents: {} of {} tokens used. At {} none takes more prompts.",
                format_tokens(self.tokens_used),
                format_tokens(self.limits.max_session_tokens),
                format_tokens(self.limits.max_session_tokens),
            ));
        }
        if !self.cost_warning_emitted
            && reached_soft_warning(self.cost_micros_used, self.limits.max_session_cost_micros)
        {
            self.cost_warning_emitted = true;
            warnings.push(format!(
                "All agents: {} of {} used. At {} none takes more prompts.",
                format_usd(self.cost_micros_used),
                format_usd(self.limits.max_session_cost_micros),
                format_usd(self.limits.max_session_cost_micros),
            ));
        }
        warnings
    }

    /// Changes one of the session's limits. It counts at once, and the
    /// warning about it is given again.
    pub fn set_session_limit(&mut self, figure: Figure, limit: u64) {
        match figure {
            Figure::Cost => {
                self.limits.max_session_cost_micros = limit;
                self.cost_warning_emitted = false;
            }
            Figure::Tokens => {
                self.limits.max_session_tokens = limit;
                self.token_warning_emitted = false;
            }
        }
    }

    fn count_kind(&self, kind: LeaseKind) -> usize {
        self.leases.values().filter(|(k, _)| *k == kind).count()
    }

    fn allocate_lease(&mut self, kind: LeaseKind, task_id: String) -> u64 {
        let id = self.next_lease_id;
        self.next_lease_id = self.next_lease_id.saturating_add(1);
        self.leases.insert(id, (kind, task_id));
        id
    }

    /// Fails once the session token or cost circuit breaker has tripped. New
    /// agents and new turns must pass this before they spend anything.
    pub fn check_session_budgets(&self) -> Result<(), QuotaError> {
        if self.tokens_used >= self.limits.max_session_tokens {
            return Err(QuotaError::TokenBudgetExceeded {
                used: self.tokens_used,
                limit: self.limits.max_session_tokens,
            });
        }
        if self.cost_micros_used >= self.limits.max_session_cost_micros {
            return Err(QuotaError::CostBudgetExceeded {
                used_micros: self.cost_micros_used,
                limit_micros: self.limits.max_session_cost_micros,
            });
        }
        Ok(())
    }

    fn check_disk_headroom(&self) -> Result<(), QuotaError> {
        if self.limits.max_disk_bytes == 0 || self.disk_bytes_used >= self.limits.max_disk_bytes {
            return Err(QuotaError::DiskBudgetExceeded {
                used_bytes: self.disk_bytes_used,
                requested_bytes: 0,
                limit_bytes: self.limits.max_disk_bytes,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "quotas_tests.rs"]
mod tests;
