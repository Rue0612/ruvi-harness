//! Standalone `collective` CLI and stdio MCP server stub.
//!
//! Accepts `--data-dir <PATH>` so it can run independently of Ruvi or
//! `ruvi-harnessd`.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use collective::mcp::McpHandler;
use collective::store::CollectiveStore;

const DATA_DIR_ENV: &str = "COLLECTIVE_DATA_DIR";
const XDG_DATA_HOME_ENV: &str = "XDG_DATA_HOME";
const HOME_ENV: &str = "HOME";
const DEFAULT_SUBDIR: &str = "collective";

const USAGE: &str = "\
collective: standalone bio-temporal AST memory and TaskCapsule CLI/MCP tool.

Usage:
  collective [--data-dir PATH] status   show data directory and stored capsules
  collective [--data-dir PATH] mcp      run newline-delimited JSON-RPC MCP server on stdio
  collective --version | --help
";

enum Action {
    Status,
    Mcp,
    Version,
    Help,
}

struct Cli {
    data_dir: Option<PathBuf>,
    action: Action,
}

fn main() -> ExitCode {
    let cli = match parse_args(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(err) => {
            eprint!("collective: {err}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match cli.action {
        Action::Version => {
            println!("collective {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Action::Help => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Action::Status => run_status(resolve_data_dir(cli.data_dir)),
        Action::Mcp => run_mcp(resolve_data_dir(cli.data_dir)),
    }
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
    let mut data_dir = None;
    let mut action = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                return Ok(Cli {
                    data_dir,
                    action: Action::Version,
                });
            }
            "--help" | "-h" => {
                return Ok(Cli {
                    data_dir,
                    action: Action::Help,
                });
            }
            "--data-dir" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "`--data-dir` requires a path".to_owned())?;
                data_dir = Some(PathBuf::from(value));
            }
            "status" if action.is_none() => action = Some(Action::Status),
            "mcp" if action.is_none() => action = Some(Action::Mcp),
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(Cli {
        data_dir,
        action: action.unwrap_or(Action::Help),
    })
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

fn run_status(data_dir: PathBuf) -> ExitCode {
    let store = CollectiveStore::new(data_dir);
    match store.list_capsules() {
        Ok(ids) => {
            println!("data_dir: {}", store.data_dir().display());
            println!("capsules: {}", ids.len());
            for id in ids {
                println!("  - {id}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("collective: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_mcp(data_dir: PathBuf) -> ExitCode {
    let handler = McpHandler::new(CollectiveStore::new(data_dir));
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout().lock();
    let mut buf = Vec::new();
    loop {
        match read_bounded_line(&mut reader, &mut buf, MAX_MCP_LINE_LEN) {
            Ok(Some(())) => {}
            Ok(None) => return ExitCode::SUCCESS,
            Err(_) => return ExitCode::FAILURE,
        }
        let Ok(line) = std::str::from_utf8(&buf) else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str(trimmed) else {
            continue;
        };
        if let Some(response) = handler.handle(&msg)
            && (writeln!(stdout, "{response}").is_err() || stdout.flush().is_err())
        {
            return ExitCode::FAILURE;
        }
    }
}

/// Largest newline-delimited MCP request accepted on stdin, in bytes (4 MiB).
const MAX_MCP_LINE_LEN: usize = 4 * 1024 * 1024;

/// Reads a single `\n`-terminated line up to `max_bytes` (excluding a trailing
/// `\n`), failing with [`io::ErrorKind::InvalidData`] if the payload exceeds
/// the limit.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<Option<()>> {
    use std::io::Read;
    buf.clear();
    let cap = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(2);
    let read = reader.by_ref().take(cap).read_until(b'\n', buf)?;
    if read == 0 {
        return Ok(None);
    }
    let payload = buf.strip_suffix(b"\n").unwrap_or(buf);
    if payload.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MCP request line exceeds maximum length",
        ));
    }
    Ok(Some(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_line_reader_rejects_oversized_mcp_lines() {
        let mut exact_with_nl = io::Cursor::new(b"123456\n");
        let mut buf = Vec::new();
        assert_eq!(
            read_bounded_line(&mut exact_with_nl, &mut buf, 6).unwrap(),
            Some(())
        );
        assert_eq!(buf, b"123456\n");
        assert_eq!(
            read_bounded_line(&mut exact_with_nl, &mut buf, 6).unwrap(),
            None
        );

        let mut exact_eof = io::Cursor::new(b"123456");
        assert_eq!(
            read_bounded_line(&mut exact_eof, &mut buf, 6).unwrap(),
            Some(())
        );
        assert_eq!(buf, b"123456");
        assert_eq!(
            read_bounded_line(&mut exact_eof, &mut buf, 6).unwrap(),
            None
        );

        let mut over_with_nl = io::Cursor::new(b"1234567\n");
        let err = read_bounded_line(&mut over_with_nl, &mut buf, 6).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let mut over_eof = io::Cursor::new(b"1234567");
        let err = read_bounded_line(&mut over_eof, &mut buf, 6).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
