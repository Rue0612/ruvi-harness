//! Runs `shell_cargo` commands for real in the agent's Zone C, with the
//! agent's own `CARGO_TARGET_DIR` kept between commands.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::agent_zone_c::{CommandConsole, CommandSetup, ConsoleRun, ZoneCCommand};
use crate::quotas::LeaseKind;

/// The program Zone C runs, resolved from the daemon's `PATH`.
const CARGO_PROGRAM: &str = "cargo";
/// Environment variable naming the home that holds `.cargo` and `.rustup`.
const HOME_ENV: &str = "HOME";
/// Keeps ANSI colour codes out of the text the agent reads.
const CARGO_COLOR_ENV: (&str, &str) = ("CARGO_TERM_COLOR", "never");

/// Keeps builds small (decision `0072`): no agent runs a debugger, and debug
/// info is most of a build. A panic still tells its file and line.
const NO_DEBUG_INFO_ENV: [(&str, &str); 2] = [
    ("CARGO_PROFILE_DEV_DEBUG", "0"),
    ("CARGO_PROFILE_TEST_DEBUG", "0"),
];
/// Whether Cargo keeps what makes the next build faster, about as big as the
/// build itself.
const INCREMENTAL_ENV: &str = "CARGO_INCREMENTAL";

/// What Cargo gets in its environment, wherever it runs.
pub(crate) fn cargo_env(home: Option<&str>, incremental: bool) -> Vec<(&'static str, &str)> {
    let incremental = if incremental { "1" } else { "0" };
    let mut env = vec![CARGO_COLOR_ENV, (INCREMENTAL_ENV, incremental)];
    env.extend_from_slice(&NO_DEBUG_INFO_ENV);
    env.extend(home.map(|home| (HOME_ENV, home)));
    env
}

/// Where and how one agent's cargo commands run.
#[derive(Clone, Debug)]
pub struct ZoneCCargo {
    /// The agent's Zone C.
    pub zone: Arc<ZoneCCommand>,
    /// The agent's own `CARGO_TARGET_DIR`, kept between commands.
    pub target_dir: PathBuf,
    /// Home whose `.cargo` and `.rustup` cargo may read.
    pub home: Option<PathBuf>,
    /// Wall-clock limit of one command.
    pub timeout: Duration,
    /// Whether builds are incremental: faster after a small change, and about
    /// twice as big.
    pub incremental: bool,
}

impl ZoneCCargo {
    /// Runs `program` with `args` where and how cargo runs, with `extra_env`
    /// besides cargo's own environment.
    ///
    /// # Errors
    /// A line for the agent when the run could not start.
    pub fn run_program(
        &self,
        program: &str,
        args: &[String],
        extra_env: &[(&str, &str)],
    ) -> Result<ConsoleRun, String> {
        let home = self.home.as_deref().map(Path::to_string_lossy);
        let mut env = cargo_env(home.as_deref(), self.incremental);
        env.extend_from_slice(extra_env);
        let setup = CommandSetup {
            program,
            target_dir: Some(&self.target_dir),
            home: self.home.as_deref(),
            fixed: &[],
            env: &env,
            timeout: self.timeout,
            place: LeaseKind::Command,
        };
        self.zone.run(&setup, args)
    }
}

impl CommandConsole for ZoneCCargo {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        self.run_program(CARGO_PROGRAM, args, &[])
    }
}
