//! `ruvi-harnessd`: user-level zero-trust supervisor daemon for `ruvi-harness`.
//!
//! - `ruvi-harnessd [--data-dir PATH] [--socket PATH] [--config PATH]`: binds
//!   the `0700` Unix socket (`SO_PEERCRED` verified) after loading trusted user
//!   policy directly from `~/.config/ruvi/config.toml`.
//! - `ruvi-harnessd sandbox-exec ...`: runs the Landlock sandbox trampoline.
//! - `ruvi-harnessd mcp-bridge`: inside Zone A, joins stdio to the agent's MCP
//!   socket.
//! - started as `git` or `cargo` (mounted over them in Zone A): the command
//!   shim, which runs the command through the agent's `shell_git` or
//!   `shell_cargo` tool; started as another Rust toolchain program, one line
//!   naming the `cargo` command to use.

use std::path::PathBuf;
use std::process::ExitCode;

use ruvi_harness_sandbox::SANDBOX_EXEC_ARG;
#[cfg(unix)]
use ruvi_harness_sandbox::mcp_bridge::{self, MCP_BRIDGE_ARG};
#[cfg(unix)]
use ruvi_harnessd::shim;
use ruvi_harnessd::trusted_config::{default_harness_data_dir, default_ruvi_config_path};

/// How often expired chats, teams, and launch logs are looked for.
#[cfg(unix)]
const TIDY_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

const USAGE: &str = "\
ruvi-harnessd: user-level zero-trust supervisor daemon for ruvi-harness.

Usage:
  ruvi-harnessd [--data-dir PATH] [--socket PATH] [--config PATH]
                                   bind the local 0700 Unix socket and serve requests
  ruvi-harnessd sandbox-exec [--read P] [--write P] [--execute P] [--network] -- PROGRAM [ARGS]
                                   run PROGRAM confined by the sandbox trampoline
  ruvi-harnessd mcp-bridge         inside Zone A, join stdio to the agent's MCP socket
  ruvi-harnessd --version | --help
";

enum Mode {
    Serve {
        data_dir: Option<PathBuf>,
        socket: Option<PathBuf>,
        config: Option<PathBuf>,
    },
    Version,
    Help,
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
        Mode::Serve {
            data_dir,
            socket,
            config,
        } => {
            let data_dir = data_dir.unwrap_or_else(default_harness_data_dir);
            let config_path = config.unwrap_or_else(default_ruvi_config_path);
            serve(data_dir, socket, &config_path)
        }
    }
}

fn parse_args(args: Vec<String>) -> Result<Mode, String> {
    let mut data_dir = None;
    let mut socket = None;
    let mut config = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--version" | "-V" => return Ok(Mode::Version),
            "--help" | "-h" => return Ok(Mode::Help),
            "--data-dir" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "`--data-dir` requires a path".to_owned())?;
                data_dir = Some(PathBuf::from(value));
            }
            "--socket" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "`--socket` requires a path".to_owned())?;
                socket = Some(PathBuf::from(value));
            }
            "--config" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "`--config` requires a path".to_owned())?;
                config = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(Mode::Serve {
        data_dir,
        socket,
        config,
    })
}

#[cfg(unix)]
fn serve(
    data_dir: PathBuf,
    socket_override: Option<PathBuf>,
    config_path: &std::path::Path,
) -> ExitCode {
    use ruvi_harnessd::connection::{ConnectionLimiter, MAX_DAEMON_CONNECTIONS, serve_connection};
    use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
    use ruvi_harnessd::supervisor::Supervisor;
    use ruvi_harnessd::trusted_config::load_trusted_config;

    let trusted_config = match load_trusted_config(config_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            // Fail closed: this file is trusted policy, so a malformed one must
            // never silently become default policy.
            eprintln!("ruvi-harnessd: {err} (in {})", config_path.display());
            return ExitCode::FAILURE;
        }
    };

    let socket_path = socket_override.unwrap_or_else(|| data_dir.join(DEFAULT_SOCKET_NAME));
    let listener = match DaemonSocket::bind(&socket_path) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("ruvi-harnessd: cannot bind socket: {err}");
            return ExitCode::FAILURE;
        }
    };
    let supervisor = Supervisor::with_config(data_dir, trusted_config);
    // Before any client can ask: only now this daemon has the socket.
    supervisor.bring_teams_back();
    let tidying = supervisor.clone();
    std::thread::spawn(move || {
        loop {
            tidying.tidy_chats();
            tidying.tidy_teams();
            tidying.tidy_launch_logs();
            std::thread::sleep(TIDY_EVERY);
        }
    });
    let limiter = ConnectionLimiter::new(MAX_DAEMON_CONNECTIONS);
    eprintln!("ruvi-harnessd: listening on {}", listener.path().display());
    loop {
        let (stream, _creds) = match listener.accept_verified() {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("ruvi-harnessd: connection rejected: {err}");
                continue;
            }
        };
        let Some(conn_guard) = limiter.try_acquire() else {
            eprintln!(
                "ruvi-harnessd: connection rejected: reached {MAX_DAEMON_CONNECTIONS} active connections"
            );
            continue;
        };
        let client_sup = supervisor.clone();
        std::thread::spawn(move || {
            let _guard = conn_guard;
            serve_connection(&client_sup, stream);
        });
    }
}

#[cfg(not(unix))]
fn serve(
    _data_dir: PathBuf,
    _socket_override: Option<PathBuf>,
    _config_path: &std::path::Path,
) -> ExitCode {
    eprintln!("ruvi-harnessd: local Unix daemon socket requires Unix (use WSL on Windows)");
    ExitCode::FAILURE
}
