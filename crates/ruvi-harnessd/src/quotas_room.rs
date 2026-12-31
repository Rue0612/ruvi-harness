//! Room for the commands beside the agents of a project (decision `0127`).
//!
//! Ruvi gives each service so many sandboxes at once. An agent keeps one while
//! it is open, so too many agents would leave none for what they run.

use std::sync::PoisonError;

use super::{GlobalQuotas, LeaseKind, NoPlace, QuotaEnforcer, QuotaError};

/// Sandboxes that Ruvi gives one service at once (`:help plugin-api`).
const SANDBOXES: usize = 64;
/// Those for what the service runs itself, such as Git and the map of the
/// code, which takes no place.
const OWN_SANDBOXES: usize = 4;

impl GlobalQuotas {
    /// How many agents fit in one project, so that every command that has a
    /// place also has a sandbox. One always does, whatever the limits say.
    #[must_use]
    pub fn agents_that_fit(&self) -> usize {
        // As many added tools as commands, counted apart.
        let commands = self.max_global_commands.saturating_mul(2);
        let kept = commands
            .saturating_add(self.max_global_small_commands)
            .saturating_add(OWN_SANDBOXES);
        SANDBOXES.saturating_sub(kept).max(1)
    }
}

impl QuotaEnforcer {
    /// Acquires one global agent execution lease for `task_id`, failing closed
    /// when token, cost, or agent concurrency caps are exhausted, or when the
    /// commands of this project need the sandboxes that are left.
    pub fn acquire_agent(&self, task_id: impl Into<String>) -> Result<u64, QuotaError> {
        self.check_session_budgets()?;
        // Between the count and the lease nobody else here takes one.
        let _one = self.starting.lock().unwrap_or_else(PoisonError::into_inner);
        self.check_room()?;
        let limit = self.config.max_global_agents;
        let place = self.places.take(LeaseKind::Agent, limit);
        let place = place.map_err(|err| match err {
            NoPlace::Full(active) => QuotaError::AgentsExhausted { active, limit },
            NoPlace::Io(err) => QuotaError::unknown(&err),
        })?;
        Ok(self.allocate_lease(LeaseKind::Agent, task_id.into(), place))
    }

    /// Whether one more agent of this project leaves its commands their room.
    fn check_room(&self) -> Result<(), QuotaError> {
        let active = self.own_places(LeaseKind::Agent);
        if active < self.config.agents_that_fit() {
            return Ok(());
        }
        Err(QuotaError::NoRoomForCommands { active })
    }

    /// Whether one more agent may run here now.
    #[must_use]
    pub fn has_free_place(&self) -> bool {
        let taken = self.snapshot().usage.active_agents;
        taken < self.config.max_global_agents && self.check_room().is_ok()
    }

    /// Whether one more agent may run here, now or once another project gives
    /// a place back. Never waits: this goes by what was seen last.
    ///
    /// A service that has places itself doesn't count on those of others. Two
    /// that did would wait for each other forever.
    #[must_use]
    pub fn may_get_a_place(&self) -> bool {
        let own = self.own_places(LeaseKind::Agent);
        let limit = self.config.max_global_agents;
        let fits = own < limit.min(self.config.agents_that_fit());
        fits && (own == 0 || self.places.last_taken().0 < limit)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::thread;

    use super::*;
    use crate::disk::DiskUse;
    use crate::shared::SharedDir;

    fn service(quotas: GlobalQuotas, shared: &Path, data: &str) -> QuotaEnforcer {
        let shared = SharedDir::new(shared);
        let disk = DiskUse::new(&shared, Path::new(data));
        QuotaEnforcer::new(quotas, &shared, disk)
    }

    fn many(small: usize) -> GlobalQuotas {
        GlobalQuotas {
            max_global_agents: 100,
            max_global_small_commands: small,
            ..GlobalQuotas::default()
        }
    }

    #[test]
    fn agents_and_all_their_commands_fit_in_the_sandboxes() {
        for quotas in [GlobalQuotas::default(), many(16), many(40)] {
            let commands = 2 * quotas.max_global_commands + quotas.max_global_small_commands;
            let all = quotas.agents_that_fit() + commands + OWN_SANDBOXES;
            assert_eq!(all, SANDBOXES, "{quotas:?}");
        }
    }

    /// Limits that leave nothing still let one agent work.
    #[test]
    fn one_agent_always_fits() {
        assert_eq!(many(64).agents_that_fit(), 1);
        assert_eq!(many(usize::MAX).agents_that_fit(), 1);
    }

    #[test]
    fn an_agent_too_many_for_the_commands_does_not_start() {
        let tmp = tempfile::tempdir().unwrap();
        let quotas = many(50);
        let fit = quotas.agents_that_fit();
        let one = service(quotas, tmp.path(), "/one");
        // All at once, so none slips in between the count and the lease.
        let leases: Vec<u64> = thread::scope(|scope| {
            let all: Vec<_> = (0..fit * 4)
                .map(|_| scope.spawn(|| one.acquire_agent("a").ok()))
                .collect();
            all.into_iter().filter_map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(leases.len(), fit);
        let full = QuotaError::NoRoomForCommands { active: fit };
        assert_eq!(one.acquire_agent("b"), Err(full));
        assert!(!one.has_free_place());
        assert!(!one.may_get_a_place());

        // Another project has its own sandboxes.
        let two = service(quotas, tmp.path(), "/two");
        assert!(two.has_free_place());
        two.acquire_agent("a").unwrap();

        one.release(leases[0]).unwrap();
        assert!(one.has_free_place());
        assert!(one.may_get_a_place());
        one.acquire_agent("b").unwrap();
    }
}
