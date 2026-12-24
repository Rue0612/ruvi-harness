//! `ruvi-harness`: thin external Ruvi plugin for the AI harness.
//!
//! - `ruvi-harness` (no arguments): plugin mode, started by Ruvi.
//! - `ruvi-harness sandbox-exec ...`: applies an agent's sandbox, then runs
//!   the agent (delegating to `ruvi-harness-sandbox`).
//! - `ruvi-harness mcp-bridge`: inside Zone A, joins stdio to the agent's MCP
//!   socket.

use std::process::ExitCode;

use ruvi_harness::{plugin, sandbox};

const USAGE: &str = "\
ruvi-harness: thin Ruvi plugin for isolated AI agent worktrees and sandboxes.

Usage:
  ruvi-harness                     plugin mode (Ruvi starts this)
  ruvi-harness sandbox-exec [--read P] [--write P] [--execute P] [--network] -- PROGRAM [ARGS]
                                   run PROGRAM confined to the given paths
  ruvi-harness mcp-bridge          inside Zone A, join stdio to the agent's MCP socket
  ruvi-harness --version | --help
";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    match first.as_ref().map(|a| a.to_string_lossy()).as_deref() {
        None => {
            let code = plugin_mode();
            // Exit at once: a blocked read of stdin must not keep the process alive.
            std::process::exit(i32::from(code != ExitCode::SUCCESS));
        }
        Some(sandbox::SANDBOX_EXEC_ARG) => {
            let code = sandbox::exec::run(args);
            ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX))
        }
        #[cfg(unix)]
        Some(sandbox::mcp_bridge::MCP_BRIDGE_ARG) => {
            let code = sandbox::mcp_bridge::run();
            ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX))
        }
        Some("--version" | "-V") => {
            println!("ruvi-harness {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprint!("ruvi-harness: unknown argument {other}\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn plugin_mode() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("ruvi-harness: cannot start: {err}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(plugin::run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("ruvi-harness: {err}");
            ExitCode::FAILURE
        }
    }
}
