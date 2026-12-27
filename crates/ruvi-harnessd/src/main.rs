//! `ruvi-harnessd`: user-level zero-trust supervisor daemon for `ruvi-harness`.
//!
//! - `ruvi-harnessd [--data-dir PATH] [--shared-dir PATH] [--socket PATH]
//!   [--config PATH]`: binds the `0700` Unix socket (`SO_PEERCRED` verified)
//!   after loading trusted user policy directly from
//!   `~/.config/ruvi/config.toml`, or from what Ruvi names when it starts the
//!   daemon as the service of one project (`service_dirs`).
//!   With `RUVI_SERVICES` set it binds none, and takes the connections that
//!   Ruvi's service opened and checked.
//!   With `--exit-when-unused` it ends once no Ruvi is open and nothing is at
//!   work.
//! - `ruvi-harnessd stop [--data-dir PATH] [--socket PATH]`: ends the daemon
//!   that runs, and waits for it.
//! - `ruvi-harnessd sandbox-exec ...`: runs the Landlock sandbox trampoline.
//! - `ruvi-harnessd mcp-bridge`: inside Zone A, joins stdio to the agent's MCP
//!   socket.
//! - started as `git` or `cargo` (mounted over them in Zone A): the command
//!   shim, which runs the command through the agent's `shell_git` or
//!   `shell_cargo` tool; started as another Rust toolchain program, one line
//!   naming the `cargo` command to use.

#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

use std::path::PathBuf;
use std::process::ExitCode;

use ruvi_harness_sandbox::SANDBOX_EXEC_ARG;
#[cfg(unix)]
use ruvi_harness_sandbox::mcp_bridge::{self, MCP_BRIDGE_ARG};
#[cfg(unix)]
use ruvi_harnessd::clients::SERVICES_ENV;
#[cfg(unix)]
use ruvi_harnessd::daemon;
use ruvi_harnessd::service_dirs::{Named, ServiceDirs};
#[cfg(unix)]
use ruvi_harnessd::shim;

const USAGE: &str = "\
ruvi-harnessd: user-level zero-trust supervisor daemon for ruvi-harness.

Usage:
  ruvi-harnessd [--data-dir PATH] [--shared-dir PATH] [--socket PATH] [--config PATH]
                [--exit-when-unused]
                                   bind the local 0700 Unix socket and serve requests;
                                   --shared-dir holds the limits, what was spent and the
                                   sign-in that several daemons share (default: --data-dir);
                                   with --exit-when-unused, end once no Ruvi is open
                                   and nothing is at work; with RUVI_SERVICES set,
                                   bind no socket and take the connections that
                                   Ruvi's service passes there
  ruvi-harnessd stop [--data-dir PATH] [--socket PATH]
                                   end the daemon that runs and wait for it
  ruvi-harnessd sandbox-exec [--read P] [--write P] [--execute P] [--network] -- PROGRAM [ARGS]
                                   run PROGRAM confined by the sandbox trampoline
  ruvi-harnessd mcp-bridge         inside Zone A, join stdio to the agent's MCP socket
  ruvi-harnessd --version | --help
";

/// The word that ends a daemon.
const STOP: &str = "stop";

enum Mode {
    Serve(Args),
    Stop(Args),
    Version,
    Help,
}

/// What a daemon is started or found with.
#[derive(Default)]
struct Args {
    dirs: Named,
    socket: Option<PathBuf>,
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
    if first.as_ref().and_then(|a| a.to_str()) == Some(SANDBOX_EXEC_ARG) {
        let code = ruvi_harness_sandbox::exec::run(raw_args);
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
        Mode::Serve(args) => ended(serve(args)),
        Mode::Stop(args) => ended(stop(args)),
    }
}

fn ended(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("ruvi-harnessd: {why}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(args: Vec<String>) -> Result<Mode, String> {
    let mut parsed = Args::default();
    let mut iter = args.into_iter().peekable();
    let stops = iter.next_if(|arg| arg == STOP).is_some();
    while let Some(arg) = iter.next() {
        let mut path = || {
            let value = iter.next().map(PathBuf::from);
            value.ok_or_else(|| format!("`{arg}` requires a path"))
        };
        match arg.as_str() {
            "--version" | "-V" => return Ok(Mode::Version),
            "--help" | "-h" => return Ok(Mode::Help),
            "--data-dir" => parsed.dirs.data = Some(path()?),
            "--shared-dir" if !stops => parsed.dirs.shared = Some(path()?),
            "--socket" => parsed.socket = Some(path()?),
            "--config" if !stops => parsed.dirs.config = Some(path()?),
            "--exit-when-unused" if !stops => parsed.exit_when_unused = true,
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(if stops {
        Mode::Stop(parsed)
    } else {
        Mode::Serve(parsed)
    })
}

#[cfg(unix)]
fn serve(args: Args) -> Result<(), String> {
    daemon::serve(daemon::Options {
        dirs: ServiceDirs::find(args.dirs)?,
        socket: args.socket,
        services: std::env::var_os(SERVICES_ENV),
        exit_when_unused: args.exit_when_unused,
    })
}

#[cfg(unix)]
fn stop(args: Args) -> Result<(), String> {
    let data_dir = match args.dirs.data {
        Some(data_dir) => data_dir,
        None => ServiceDirs::find(args.dirs)?.data,
    };
    daemon::stop(&data_dir, args.socket)
}

#[cfg(not(unix))]
const NEEDS_UNIX: &str = "local Unix daemon socket requires Unix (use WSL on Windows)";

#[cfg(not(unix))]
fn serve(_args: Args) -> Result<(), String> {
    Err(NEEDS_UNIX.to_owned())
}

#[cfg(not(unix))]
fn stop(_args: Args) -> Result<(), String> {
    Err(NEEDS_UNIX.to_owned())
}
