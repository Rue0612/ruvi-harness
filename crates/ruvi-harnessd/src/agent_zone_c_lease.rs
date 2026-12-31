//! The place that a command holds while it runs, and the wait for it
//! (decision `0123`).

use std::fmt::Debug;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::RunStop;

use super::{CommandSetup, NOT_STARTED, ZoneCCommand};
use crate::agent_shell_cargo::TurnMode;
use crate::line::Waiter;
use crate::quotas::LeaseKind;
use crate::turn_waits::{Runs, TurnWaits, Waits};

/// Takes and returns the places for commands of all agents.
pub trait CommandLeases: Send + Sync + Debug {
    /// Waits for a place of `kind` for a command of `task_id`, until it is the
    /// turn of `who`. The test of a `review` goes first.
    ///
    /// # Errors
    /// Why there is none: `who` left or waited for too long, or nobody can tell
    /// which are free.
    fn wait(&self, kind: LeaseKind, task: (&str, bool), who: &dyn Waiter) -> Result<u64, String>;
    /// Takes one place of `kind` for `task_id` now.
    ///
    /// # Errors
    /// When all are taken.
    fn acquire(&self, kind: LeaseKind, task_id: &str) -> Result<u64, String>;
    /// Returns one that [`Self::wait`] or [`Self::acquire`] gave.
    fn release(&self, lease_id: u64);
}

/// For whom commands run.
#[derive(Clone, Debug)]
pub enum Caller {
    /// An agent in a turn of this mode, which tells the user that it waits.
    Agent(Arc<TurnMode>, Arc<TurnWaits>),
    /// The test of a review or of a team's task. It goes before the agents.
    Review,
}

/// How far an agent's builds and tests step back when others want the
/// processor: as far as they can (decision `0140`).
const AGENT_NICE: u8 = 19;
/// The same for those of a review, which the user waits for. They go before
/// the agents'.
const REVIEW_NICE: u8 = 10;

impl Caller {
    /// How far a command with a place of `kind` steps back. Small ones and
    /// added tools, which somebody waits for, don't.
    pub(super) const fn steps_back(&self, kind: LeaseKind) -> Option<u8> {
        match (kind, self) {
            (LeaseKind::Command, Self::Agent(..)) => Some(AGENT_NICE),
            (LeaseKind::Command, Self::Review) => Some(REVIEW_NICE),
            (LeaseKind::Agent | LeaseKind::Small | LeaseKind::Tool, _) => None,
        }
    }
}

/// A command that waits for its place.
struct Waiting<'a> {
    caller: &'a Caller,
    /// What ends the command.
    stop: &'a RunStop,
    /// The end of the turn that called it.
    turn: Option<RunStop>,
    /// The command, for the user.
    name: &'a str,
}

impl Waiter for Waiting<'_> {
    fn left(&self) -> bool {
        self.stop.is_stopped() || self.turn.as_ref().is_some_and(RunStop::is_stopped)
    }

    fn waits(&self) -> Option<Waits<'_>> {
        match self.caller {
            Caller::Agent(_, waits) => Some(waits.enter(self.name)),
            Caller::Review => None,
        }
    }
}

/// Returns its place when dropped, whatever happens to the run.
pub(super) struct LeaseGuard {
    leases: Arc<dyn CommandLeases>,
    lease_id: u64,
    /// The time of the agent's turn goes on.
    runs: Option<Runs>,
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        self.leases.release(self.lease_id);
    }
}

impl ZoneCCommand {
    /// Waits for the place of `setup` with `args`, and says how long that
    /// took. It leaves the line with `stop`, and when the turn that called it
    /// ends.
    pub(super) fn wait_for_place(
        &self,
        setup: &CommandSetup<'_>,
        args: &[String],
        stop: &RunStop,
    ) -> Result<(LeaseGuard, Duration), String> {
        let started = Instant::now();
        let turn = match &self.caller {
            // Between two turns, that of the last one is over already.
            Caller::Agent(mode, _) => Some(mode.turn().1).filter(|turn| !turn.is_stopped()),
            Caller::Review => None,
        };
        let who = Waiting {
            caller: &self.caller,
            stop,
            turn,
            name: &name_of(setup.program, args),
        };
        let review = matches!(self.caller, Caller::Review);
        let task = (&*self.task_id, review);
        let lease = self.leases.wait(setup.place, task, &who);
        let mut guard = self.guard(setup.program, lease)?;
        if let Caller::Agent(_, waits) = &self.caller {
            guard.runs = Some(waits.runs());
        }
        Ok((guard, started.elapsed()))
    }

    /// The place of an added tool, which stays open while its agent runs other
    /// commands. So it never waits for one: the agent that has it may be
    /// waiting too, and then nobody would go on.
    pub(super) fn place_now(&self, setup: &CommandSetup<'_>) -> Result<LeaseGuard, String> {
        self.guard(
            setup.program,
            self.leases.acquire(setup.place, &self.task_id),
        )
    }

    fn guard(&self, program: &str, lease: Result<u64, String>) -> Result<LeaseGuard, String> {
        Ok(LeaseGuard {
            lease_id: lease.map_err(|err| format!("{program}{NOT_STARTED}{err}"))?,
            leases: Arc::clone(&self.leases),
            runs: None,
        })
    }
}

/// `cargo test` for `/usr/bin/cargo test -p x`.
fn name_of(program: &str, args: &[String]) -> String {
    let file = Path::new(program).file_name();
    let name = file.and_then(|name| name.to_str()).unwrap_or(program);
    match args.first() {
        Some(first) => format!("{name} {first}"),
        None => name.to_owned(),
    }
}

#[cfg(test)]
#[path = "agent_zone_c_lease_tests.rs"]
mod tests;
