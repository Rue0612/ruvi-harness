//! `ruvi-harnessd`: user-level zero-trust supervisor daemon for `ruvi-harness`.
//!
//! - `ruvi-harnessd [--data-dir PATH] [--socket PATH]`: binds the `0700` Unix
//!   socket (`SO_PEERCRED` verified) and serves local daemon JSON-RPC requests.
//! - `ruvi-harnessd sandbox-exec ...`: runs the Landlock sandbox trampoline.

use std::path::PathBuf;
use std::process::ExitCode;

use ruvi_harness_sandbox::SANDBOX_EXEC_ARG;

const DATA_DIR_ENV: &str = "RUVI_HARNESS_DATA_DIR";
const XDG_DATA_HOME_ENV: &str = "XDG_DATA_HOME";
const HOME_ENV: &str = "HOME";
const DEFAULT_SUBDIR: &str = "ruvi-harness";

const USAGE: &str = "\
ruvi-harnessd: user-level zero-trust supervisor daemon for ruvi-harness.

Usage:
  ruvi-harnessd [--data-dir PATH] [--socket PATH]
                                   bind the local 0700 Unix socket and serve requests
  ruvi-harnessd sandbox-exec [--read P] [--write P] [--execute P] [--network] -- PROGRAM [ARGS]
                                   run PROGRAM confined by the sandbox trampoline
  ruvi-harnessd --version | --help
";

enum Mode {
    Serve {
        data_dir: Option<PathBuf>,
        socket: Option<PathBuf>,
    },
    Version,
    Help,
}

fn main() -> ExitCode {
    let mut raw_args = std::env::args_os().skip(1);
    let first = raw_args.next();
    if first.as_ref().and_then(|a| a.to_str()) == Some(SANDBOX_EXEC_ARG) {
        let code = ruvi_harness_sandbox::exec::run(raw_args);
        return ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX));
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
        Mode::Serve { data_dir, socket } => serve(resolve_data_dir(data_dir), socket),
    }
}

fn parse_args(args: Vec<String>) -> Result<Mode, String> {
    let mut data_dir = None;
    let mut socket = None;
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
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(Mode::Serve { data_dir, socket })
}

fn resolve_data_dir(flag: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = flag {
        return dir;
    }
    if let Some(env_dir) = std::env::var_os(DATA_DIR_ENV) {
        return PathBuf::from(env_dir);
    }
    if let Some(xdg) = std::env::var_os(XDG_DATA_HOME_ENV) {
        return PathBuf::from(xdg).join(DEFAULT_SUBDIR);
    }
    if let Some(home) = std::env::var_os(HOME_ENV) {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join(DEFAULT_SUBDIR);
    }
    PathBuf::from(DEFAULT_SUBDIR)
}

#[cfg(unix)]
fn serve(data_dir: PathBuf, socket_override: Option<PathBuf>) -> ExitCode {
    use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
    use ruvi_harnessd::supervisor::{GlobalQuotas, Supervisor};

    let socket_path = socket_override.unwrap_or_else(|| data_dir.join(DEFAULT_SOCKET_NAME));
    let listener = match DaemonSocket::bind(&socket_path) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("ruvi-harnessd: cannot bind socket: {err}");
            return ExitCode::FAILURE;
        }
    };
    let supervisor = Supervisor::new(data_dir, GlobalQuotas::default());
    eprintln!("ruvi-harnessd: listening on {}", listener.path().display());
    loop {
        let (stream, _creds) = match listener.accept_verified() {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("ruvi-harnessd: connection rejected: {err}");
                continue;
            }
        };
        let client_sup = supervisor.clone();
        std::thread::spawn(move || handle_client(&client_sup, stream));
    }
}

#[cfg(unix)]
fn handle_client(
    supervisor: &ruvi_harnessd::supervisor::Supervisor,
    stream: std::os::unix::net::UnixStream,
) {
    use std::io::{BufRead, BufReader, Write};

    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let reader = BufReader::new(stream);
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str(trimmed) else {
            continue;
        };
        if let Some(response) = supervisor.handle_request(&msg)
            && (writeln!(writer, "{response}").is_err() || writer.flush().is_err())
        {
            break;
        }
    }
}

#[cfg(not(unix))]
fn serve(_data_dir: PathBuf, _socket_override: Option<PathBuf>) -> ExitCode {
    eprintln!("ruvi-harnessd: local Unix daemon socket requires Unix (use WSL on Windows)");
    ExitCode::FAILURE
}
