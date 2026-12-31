//! The places of commands: to wait for one, or to take one now.

use super::{LeaseKind, NoPlace, QuotaEnforcer, QuotaError};
use crate::line::{Left, Waiter, Wanted};

impl QuotaEnforcer {
    /// How many places of `kind` there are.
    const fn places_of(&self, kind: LeaseKind) -> usize {
        match kind {
            LeaseKind::Agent => self.config.max_global_agents,
            LeaseKind::Command | LeaseKind::Tool => self.config.max_global_commands,
            LeaseKind::Small => self.config.max_global_small_commands,
        }
    }

    /// Waits for a place of `kind` for a command of `task_id`, until it is the
    /// turn of `who`. The test of a `review` goes before agents.
    pub fn wait_for_command(
        &self,
        kind: LeaseKind,
        (task_id, review): (&str, bool),
        who: &dyn Waiter,
    ) -> Result<u64, Left> {
        let wanted = Wanted {
            kind,
            max: self.places_of(kind),
            task: task_id,
            review,
        };
        let place = self.line.wait(&self.places, &wanted, who)?;
        Ok(self.allocate_lease(kind, task_id.to_owned(), place))
    }

    /// Acquires one place of `kind` for a command of `task_id` now, failing
    /// closed when all are taken.
    pub fn acquire_command(
        &self,
        kind: LeaseKind,
        task_id: impl Into<String>,
    ) -> Result<u64, QuotaError> {
        let limit = self.places_of(kind);
        let place = self.places.take(kind, limit);
        let place = place.map_err(|err| match err {
            NoPlace::Full(active) => QuotaError::CommandsExhausted { active, limit },
            NoPlace::Io(err) => QuotaError::unknown(&err),
        })?;
        Ok(self.allocate_lease(kind, task_id.into(), place))
    }
}
