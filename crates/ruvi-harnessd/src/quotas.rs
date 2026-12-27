//! Global cross-project execution quotas owned by `ruvi-harnessd` (Zone B,
//! Ruvi ADR 0015).
//!
//! Repository-local files can never widen or bypass these limits. Quotas track
//! concurrent agents, concurrent Zone C console commands, disk budget, session
//! tokens, and estimated session cost (in USD microdollars) across all tasks
//! and projects.
//!
//! Each project has a service of its own (decision `0081`), so nothing is
//! counted in memory: limits, spend, places and disk use come from the folder
//! that all services share, at each look.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::day_spend::DaySpend;
use crate::disk::DiskUse;
use crate::limits::Limits;
use crate::places::{NoPlace, Place, Places};
use crate::shared::SharedDir;
use crate::spend_format::{format_bytes, format_tokens, format_usd, reached_soft_warning};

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
    #[error("global agent quota exhausted ({active}/{limit} active, in all projects)")]
    AgentsExhausted {
        /// Currently active agent leases.
        active: usize,
        /// Configured cap.
        limit: usize,
    },
    /// Global concurrent console command cap reached.
    #[error("global console command quota exhausted ({active}/{limit} active, in all projects)")]
    CommandsExhausted {
        /// Currently active command leases.
        active: usize,
        /// Configured cap.
        limit: usize,
    },
    /// The agents' files take all the disk they may.
    #[error(
        "the agents' files take {}{} and the limit is {}, so no new worktree is made. Review or discard one in `:harnessworktrees`, or raise `max_disk_bytes`",
        format_bytes(*.used_bytes),
        elsewhere(*.elsewhere_bytes),
        format_bytes(*.limit_bytes)
    )]
    DiskBudgetExceeded {
        /// Observed bytes currently used.
        used_bytes: u64,
        /// How much of it is in projects of other services.
        elsewhere_bytes: u64,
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
    /// What all projects share can't be read or locked, so nobody knows what
    /// is left.
    #[error("what all projects share can't be used, so nothing starts: {0}")]
    Unknown(String),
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
    /// Disk the agents' files took when a worktree was last made, in bytes.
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

/// Cross-project quota enforcer and circuit breaker of one service.
#[derive(Debug)]
pub struct QuotaEnforcer {
    /// What the config says, where the user chose nothing else.
    config: GlobalQuotas,
    limits: Limits,
    spend: DaySpend,
    places: Places,
    disk: DiskUse,
    next_lease_id: u64,
    /// The places this service took.
    leases: BTreeMap<u64, (LeaseKind, String, Place)>,
    /// Disk use when it was last measured.
    disk_bytes_used: u64,
    token_warning: Option<Told>,
    cost_warning: Option<Told>,
}

/// The day and the limit that a warning was about. Another of either is
/// worth another warning.
type Told = (String, u64);

impl QuotaEnforcer {
    /// Enforces `config`, and what the user chose, on what all services in
    /// `shared` use together. `disk` is the use of this one.
    #[must_use]
    pub fn new(config: GlobalQuotas, shared: &SharedDir, disk: DiskUse) -> Self {
        Self {
            config,
            limits: Limits::of(shared),
            spend: DaySpend::new(shared),
            places: Places::new(shared),
            disk,
            next_lease_id: 1,
            leases: BTreeMap::new(),
            disk_bytes_used: 0,
            token_warning: None,
            cost_warning: None,
        }
    }

    /// The limits that hold now.
    #[must_use]
    pub fn limits(&self) -> GlobalQuotas {
        self.limits.get().over(self.config)
    }

    /// Snapshot of current limits and live consumption counters.
    #[must_use]
    pub fn snapshot(&self) -> QuotaSnapshot {
        let spent = self.spend.now();
        QuotaSnapshot {
            limits: self.limits(),
            usage: QuotaUsage {
                active_agents: self.count_kind(LeaseKind::Agent),
                active_commands: self.count_kind(LeaseKind::Command),
                disk_bytes_used: self.disk_bytes_used,
                tokens_used: spent.tokens,
                cost_micros_used: spent.cost_micros,
            },
        }
    }

    /// Acquires one global agent execution lease for `task_id`, failing closed
    /// when token, cost, or agent concurrency caps are exhausted.
    pub fn acquire_agent(&mut self, task_id: impl Into<String>) -> Result<u64, QuotaError> {
        self.check_session_budgets()?;
        let limit = self.config.max_global_agents;
        let place = self.places.take(LeaseKind::Agent, limit);
        let place = place.map_err(|err| match err {
            NoPlace::Full(active) => QuotaError::AgentsExhausted { active, limit },
            NoPlace::Io(err) => QuotaError::Unknown(err.to_string()),
        })?;
        Ok(self.allocate_lease(LeaseKind::Agent, task_id.into(), place))
    }

    /// Acquires one global Zone C console command lease for `task_id`, failing
    /// closed when the command concurrency cap is exhausted.
    pub fn acquire_command(&mut self, task_id: impl Into<String>) -> Result<u64, QuotaError> {
        let limit = self.config.max_global_commands;
        let place = self.places.take(LeaseKind::Command, limit);
        let place = place.map_err(|err| match err {
            NoPlace::Full(active) => QuotaError::CommandsExhausted { active, limit },
            NoPlace::Io(err) => QuotaError::Unknown(err.to_string()),
        })?;
        Ok(self.allocate_lease(LeaseKind::Command, task_id.into(), place))
    }

    /// Releases a previously acquired lease, freeing its concurrency slot.
    pub fn release(&mut self, lease_id: u64) -> Result<LeaseKind, QuotaError> {
        self.leases
            .remove(&lease_id)
            .map(|(kind, _, _)| kind)
            .ok_or(QuotaError::UnknownLease(lease_id))
    }

    /// Releases every active lease owned by `task_id`, returning how many were
    /// freed.
    pub fn release_for_task(&mut self, task_id: &str) -> usize {
        let before = self.leases.len();
        self.leases.retain(|_, (_, owner, _)| owner != task_id);
        before.saturating_sub(self.leases.len())
    }

    /// Whether a new worktree fits, now that the agents' files of this
    /// service take `own_bytes`. Agents that already run go on.
    pub fn check_disk(&mut self, own_bytes: u64) -> Result<(), QuotaError> {
        let elsewhere_bytes = self
            .disk
            .tell(own_bytes)
            .and_then(|()| self.disk.elsewhere())
            .map_err(|err| QuotaError::Unknown(err.to_string()))?;
        let used_bytes = own_bytes.saturating_add(elsewhere_bytes);
        self.disk_bytes_used = used_bytes;
        let limit_bytes = self.config.max_disk_bytes;
        if used_bytes >= limit_bytes {
            return Err(QuotaError::DiskBudgetExceeded {
                used_bytes,
                elsewhere_bytes,
                limit_bytes,
            });
        }
        Ok(())
    }

    /// Accumulates token and cost consumption and trips the session circuit
    /// breaker once either limit is reached or exceeded.
    pub fn record_usage(&self, tokens: u64, cost_micros: u64) -> Result<(), QuotaError> {
        self.spend.add(tokens, cost_micros);
        self.check_session_budgets()
    }

    /// The user asks for something on `day`: the first time starts a new count
    /// of what all services spend. When that fails, the old one goes on.
    pub fn start_day(&self, day: &str) {
        if let Err(err) = self.spend.starts(day) {
            eprintln!("ruvi-harnessd: the count of a new day does not start: {err}");
        }
    }

    /// Writes what was spent and could not be written before.
    pub fn keep_spend(&self) {
        if let Err(err) = self.spend.keep() {
            eprintln!("ruvi-harnessd: what was spent today is not kept: {err}");
        }
    }

    /// Emits one-time soft warnings when session token or cost usage reaches
    /// 80% of its configured limit without tripping the hard cap.
    pub fn take_soft_warnings(&mut self) -> Vec<String> {
        if self.check_session_budgets().is_err() {
            return Vec::new();
        }
        let (spent, limits) = (self.spend.now(), self.limits());
        let mut warnings = Vec::new();
        let cap = limits.max_session_tokens;
        let told = Some((spent.day.clone(), cap));
        if self.token_warning != told && reached_soft_warning(spent.tokens, cap) {
            self.token_warning = told;
            warnings.push(format!(
                "All agents: {} of {} tokens used. At {} none takes more prompts.",
                format_tokens(spent.tokens),
                format_tokens(cap),
                format_tokens(cap),
            ));
        }
        let cap = limits.max_session_cost_micros;
        let told = Some((spent.day, cap));
        if self.cost_warning != told && reached_soft_warning(spent.cost_micros, cap) {
            self.cost_warning = told;
            warnings.push(format!(
                "All agents: {} of {} used. At {} none takes more prompts.",
                format_usd(spent.cost_micros),
                format_usd(cap),
                format_usd(cap),
            ));
        }
        warnings
    }

    /// How many places all services took. When nobody can tell, those of this
    /// one: to start more needs the same lock, and is refused then.
    fn count_kind(&self, kind: LeaseKind) -> usize {
        self.places.taken(kind).unwrap_or_else(|err| {
            eprintln!("ruvi-harnessd: what other projects use isn't known: {err}");
            self.leases.values().filter(|(k, _, _)| *k == kind).count()
        })
    }

    fn allocate_lease(&mut self, kind: LeaseKind, task_id: String, place: Place) -> u64 {
        let id = self.next_lease_id;
        self.next_lease_id = self.next_lease_id.saturating_add(1);
        self.leases.insert(id, (kind, task_id, place));
        id
    }

    /// Fails once the session token or cost circuit breaker has tripped. New
    /// agents and new turns must pass this before they spend anything.
    pub fn check_session_budgets(&self) -> Result<(), QuotaError> {
        let (spent, limits) = (self.spend.now(), self.limits());
        if spent.tokens >= limits.max_session_tokens {
            return Err(QuotaError::TokenBudgetExceeded {
                used: spent.tokens,
                limit: limits.max_session_tokens,
            });
        }
        if spent.cost_micros >= limits.max_session_cost_micros {
            return Err(QuotaError::CostBudgetExceeded {
                used_micros: spent.cost_micros,
                limit_micros: limits.max_session_cost_micros,
            });
        }
        Ok(())
    }
}

/// Says how much of the disk use the user finds only in other projects.
fn elsewhere(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    format!(" ({} of it in other projects)", format_bytes(bytes))
}

#[cfg(test)]
#[path = "quotas_tests.rs"]
mod tests;
