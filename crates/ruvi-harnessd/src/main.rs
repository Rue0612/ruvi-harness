//! `ruvi-harnessd`: user-level zero-trust supervisor daemon for `ruvi-harness`.
//!
//! - `ruvi-harnessd [--data-dir PATH] [--shared-dir PATH] [--config PATH]`:
//!   loads trusted user policy from what Ruvi names when it starts the daemon
//!   as the service of one project (`service_dirs`), and takes the
//!   connections that Ruvi's service opened and checked, on the socket in
//!   `RUVI_SERVICES`. It never listens itself.
//!   With `--exit-when-unused` it ends once no Ruvi is open and nothing is at
//!   work.
//! - `ruvi-harnessd zone-relay ...`: inside Zone A, stands between the agent
//!   and its proxy.
//! - `ruvi-harnessd mcp-bridge`: inside Zone A, joins stdio to the agent's MCP
//!   socket.
//! - started as `git` or `cargo` (mounted over them in Zone A): the command
//!   shim, which runs the command through the agent's `shell_git` or
//!   `shell_cargo` tool; started as another Rust toolchain program, one line
//!   naming the `cargo` command to use.

#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

use std::path::PathBuf;
use std::process::ExitCode;

#[cfg(unix)]
use ruvi_harness_sandbox::mcp_bridge::{self, MCP_BRIDGE_ARG};
#[cfg(target_os = "linux")]
use ruvi_harness_sandbox::{SERVICES_ENV, ZONE_RELAY_ARG};
#[cfg(target_os = "linux")]
use ruvi_harnessd::daemon;
use ruvi_harnessd::service_dirs::Named;
#[cfg(target_os = "linux")]
use ruvi_harnessd::service_dirs::ServiceDirs;
#[cfg(unix)]
use ruvi_harnessd::shim;

const USAGE: &str = "\
ruvi-harnessd: user-level zero-trust supervisor daemon for ruvi-harness.

Usage:
  ruvi-harnessd [--data-dir PATH] [--shared-dir PATH] [--config PATH] [--exit-when-unused]
                                   serve one project; Ruvi starts it, and passes it the
                                   connections on the socket in RUVI_SERVICES;
                                   --shared-dir holds the limits, what was spent and the
                                   sign-in that several daemons share (default: --data-dir);
                                   with --exit-when-unused, end once no Ruvi is open
                                   and nothing is at work
  ruvi-harnessd zone-relay --proxy-socket PATH [--callback-socket PATH] -- PROGRAM [ARGS]
                                   inside Zone A, run PROGRAM with its proxy
  ruvi-harnessd mcp-bridge         inside Zone A, join stdio to the agent's MCP socket
  ruvi-harnessd --version | --help
";

enum Mode {
    Serve(Args),
    Version,
    Help,
}

/// What a daemon is started with.
#[derive(Default)]
struct Args {
    dirs: Named,
    exit_when_unused: bool,
}

fn main() -> ExitCode {
    #[cfg(unix)]
    if let Some(line) = std::env::args_os().next().and_then(|a| shim::refusal(&a)) {
        eprintln!("{line}");
        return ExitCode::from(u8::try_from(shim::EXIT_DENIED).unwrap_or(u8::MAX));
    }
    #[cfg(unix)]
    if let Some(tool) = std::env::args_os().next().and_then(|a| shim::shim_tool(&a)) {
        let code = shim::run(tool, std::env::args_os().skip(1));
        return ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX));
    }
    let mut raw_args = std::env::args_os().skip(1);
    let first = raw_args.next();
    #[cfg(target_os = "linux")]
    if first.as_ref().and_then(|a| a.to_str()) == Some(ZONE_RELAY_ARG) {
        let code = ruvi_harness_sandbox::zone_relay::run(raw_args);
        return ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX));
    }
    #[cfg(unix)]
    if first.as_ref().and_then(|a| a.to_str()) == Some(MCP_BRIDGE_ARG) {
        return ExitCode::from(u8::try_from(mcp_bridge::run()).unwrap_or(u8::MAX));
    }
    let rest: Vec<String> = first
        .into_iter()
        .chain(raw_args)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mode = match parse_args(rest) {
        Ok(mode) => mode,
        Err(err) => {
            eprint!("ruvi-harnessd: {err}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match mode {
        Mode::Version => {
            println!("ruvi-harnessd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Mode::Help => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Mode::Serve(args) => match serve(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                eprintln!("ruvi-harnessd: {why}");
                ExitCode::FAILURE
            }
        },
    }
}

fn parse_args(args: Vec<String>) -> Result<Mode, String> {
    let mut parsed = Args::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let mut path = || {
            let value = iter.next().map(PathBuf::from);
            value.ok_or_else(|| format!("`{arg}` requires a path"))
        };
        match arg.as_str() {
            "--version" | "-V" => return Ok(Mode::Version),
            "--help" | "-h" => return Ok(Mode::Help),
            "--data-dir" => parsed.dirs.data = Some(path()?),
            "--shared-dir" => parsed.dirs.shared = Some(path()?),
            "--config" => parsed.dirs.config = Some(path()?),
            "--exit-when-unused" => parsed.exit_when_unused = true,
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(Mode::Serve(parsed))
}

#[cfg(target_os = "linux")]
fn serve(args: Args) -> Result<(), String> {
    daemon::serve(daemon::Options {
        dirs: ServiceDirs::find(args.dirs)?,
        services: std::env::var_os(SERVICES_ENV),
        exit_when_unused: args.exit_when_unused,
    })
}

#[cfg(not(target_os = "linux"))]
fn serve(_args: Args) -> Result<(), String> {
    Err("needs Linux: only there Ruvi can start it in a sandbox".to_owned())
}
