//! Runs `shell_cargo` commands for real in the agent's Zone C, with the
//! agent's own `CARGO_TARGET_DIR` kept between commands.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::agent_zone_c::{CommandConsole, CommandSetup, ConsoleRun, ZoneCCommand};

/// The program Zone C runs, resolved from the daemon's `PATH`.
const CARGO_PROGRAM: &str = "cargo";
/// Environment variable naming the home that holds `.cargo` and `.rustup`.
const HOME_ENV: &str = "HOME";
/// Keeps ANSI colour codes out of the text the agent reads.
const CARGO_COLOR_ENV: (&str, &str) = ("CARGO_TERM_COLOR", "never");

/// Where and how one agent's cargo commands run.
#[derive(Debug)]
pub struct ZoneCCargo {
    /// The agent's Zone C.
    pub zone: Arc<ZoneCCommand>,
    /// The agent's own `CARGO_TARGET_DIR`, kept between commands.
    pub target_dir: PathBuf,
    /// Home whose `.cargo` and `.rustup` cargo may read.
    pub home: Option<PathBuf>,
    /// Wall-clock limit of one command.
    pub timeout: Duration,
}

impl CommandConsole for ZoneCCargo {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        let home = self
            .home
            .as_ref()
            .map(|home| home.to_string_lossy().into_owned());
        let mut env = vec![CARGO_COLOR_ENV];
        if let Some(home) = &home {
            env.push((HOME_ENV, home.as_str()));
        }
        let setup = CommandSetup {
            program: CARGO_PROGRAM,
            target_dir: Some(&self.target_dir),
            home: self.home.as_deref(),
            env: &env,
            timeout: self.timeout,
        };
        self.zone.run(&setup, args)
    }
}
