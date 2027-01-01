//! What a tool plugin runs: a program that stays open in an agent's Zone C
//! (decision `0114`), and one that draws a picture (decision `0120`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::{LongRun, PictureSpec, RunOutcome, RunStop, ZoneTool};

use super::{
    AGENT_STOPPED, COMMAND_DIR_PREFIX, CommandSetup, NOT_STARTED, ZoneCCommand, lease::LeaseGuard,
};
use crate::worktrees::closed::delete;

/// Longest wait for a picture.
const PICTURE_TIMEOUT: Duration = Duration::from_secs(20);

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

    /// Lets the tool's `program` draw `input`, with the look of the terminal of
    /// the user whose home is `home`. It takes no console lease: it is short,
    /// and the tool that asks for it holds one.
    ///
    /// # Errors
    /// Why it could not start.
    pub fn draw(
        &self,
        program: &Path,
        home: Option<&Path>,
        input: &str,
        stop: &RunStop,
    ) -> Result<RunOutcome, String> {
        let tmp_dir = self.new_dir(COMMAND_DIR_PREFIX);
        let scratch = Scratch(tmp_dir.map_err(|err| err.to_string())?);
        let spec = PictureSpec {
            program,
            tmp_dir: &scratch.0,
            home,
            timeout: PICTURE_TIMEOUT,
        };
        let drawn = self.sandboxes.draw(&spec, input, stop);
        drawn.map_err(|err| err.to_string())
    }
}
