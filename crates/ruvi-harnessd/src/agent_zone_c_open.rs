//! A program that stays open in an agent's Zone C, for a tool plugin
//! (decision `0114`).

use std::path::PathBuf;
use std::time::Instant;

use ruvi_harness_sandbox::{LongRun, RunStop, ZoneTool};

use super::{AGENT_STOPPED, CommandSetup, NOT_STARTED, ZoneCCommand, lease::LeaseGuard};
use crate::worktrees::closed::delete;

/// A program's temporary directory, deleted when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = delete(&self.0);
    }
}

/// What a program has while it is open. The directory goes before the lease.
struct Holds {
    _scratch: Scratch,
    _lease: LeaseGuard,
}

impl ZoneCCommand {
    /// Starts `tool` with the rest of `setup`, whose time limit is how long it
    /// stays open. It holds one console lease until it is gone. It also ends
    /// with `stop`, and when the agent is stopped.
    ///
    /// # Errors
    /// A line for the agent when it could not start.
    pub fn open(
        &self,
        setup: &CommandSetup<'_>,
        tool: &ZoneTool<'_>,
        stop: RunStop,
    ) -> Result<LongRun, String> {
        let name = setup.program;
        if self.stop.is_stopped() {
            return Err(format!("{name}{NOT_STARTED}{AGENT_STOPPED}"));
        }
        let lease = self.place_now(setup)?;
        let tmp_dir = self
            .tmp_dir(setup)
            .map_err(|err| format!("{name}{NOT_STARTED}{err}"))?;
        let holds = Holds {
            _scratch: Scratch(tmp_dir.clone()),
            _lease: lease,
        };
        let stops = [self.stop.clone(), stop];
        let ends_at = Instant::now() + setup.timeout;
        self.with_spec(setup, &tmp_dir, &[], |spec| {
            self.sandboxes
                .open_zone_c(spec, tool, (ends_at, &stops), holds)
        })
        .map_err(|err| format!("{name}{NOT_STARTED}{err}"))
    }
}
