//! Command shims (command shims design §2.3a): when Zone A runs `git` or
//! `cargo`, the file it finds is this binary, mounted over the real one.
//! Started under a shimmed name, the binary calls the matching console tool
//! on the agent's MCP socket instead, so the command runs under the daemon's
//! policy in Zone C, never in Zone A.
//!
//! The other Rust toolchain programs ([`REFUSED`]) are covered too, so no
//! real toolchain binary is left in Zone A; they print one fixed line naming
//! the `cargo` command to use and exit with [`EXIT_DENIED`].
//!
//! The shim prints the tool's compact answer (ending with the `output_read`
//! handle line) and exits with the real command's status. A refusal goes to
//! stderr with [`EXIT_DENIED`]; a shim that cannot get an answer, or a
//! command ended by a signal or its time limit, exits with [`EXIT_FAILED`].

use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harness_sandbox::bounded_line::{BoundedLine, read_bounded_bytes};
use ruvi_harness_sandbox::mcp_bridge::MAX_MCP_MESSAGE_BYTES;
use serde_json::{Value, json};

use crate::agent_shell_cargo::TOOL_SHELL_CARGO;
use crate::agent_shell_git::TOOL_SHELL_GIT;
use crate::agent_zone_c::EXIT_CODE_META;

/// The git program name.
const GIT: &str = "git";
/// The cargo program name.
const CARGO: &str = "cargo";
/// Programs covered in Zone A, with the console tool each one calls.
pub const SHIMS: &[(&str, &str)] = &[(GIT, TOOL_SHELL_GIT), (CARGO, TOOL_SHELL_CARGO)];
/// Rust toolchain programs covered in Zone A that have no tool of their
/// own, each with the one line it answers instead of running. Everything
/// they could do runs in Zone C through `cargo`, or not at all.
pub const REFUSED: &[(&str, &str)] = &[
    (
        "cargo-clippy",
        "cargo-clippy is not available to agents; use `cargo clippy`",
    ),
    (
        "cargo-fmt",
        "cargo-fmt is not available to agents; use `cargo fmt --check`",
    ),
    (
        "cargo-miri",
        "cargo-miri is not available to agents; use `cargo test`",
    ),
    (
        "clippy-driver",
        "clippy-driver is not available to agents; use `cargo clippy`",
    ),
    (
        "rls",
        "rls is not available to agents: it is a long-running server",
    ),
    (
        "rust-analyzer",
        "rust-analyzer is not available to agents: it is a long-running server",
    ),
    ("rust-gdb", "debuggers are not available to agents"),
    ("rust-gdbgui", "debuggers are not available to agents"),
    ("rust-lldb", "debuggers are not available to agents"),
    (
        "rustc",
        "rustc is not available to agents; use `cargo check` or `cargo test`",
    ),
    (
        "rustdoc",
        "rustdoc is not available to agents; use `cargo check`",
    ),
    (
        "rustfmt",
        "rustfmt is not available to agents; use `cargo fmt --check`",
    ),
    (
        "rustup",
        "rustup is not available to agents: it changes toolchains over the network",
    ),
];
/// Every program covered in Zone A: the [`SHIMS`] and the [`REFUSED`].
pub const SHIMMED_PROGRAMS: &[&str] = &[
    GIT,
    CARGO,
    "cargo-clippy",
    "cargo-fmt",
    "cargo-miri",
    "clippy-driver",
    "rls",
    "rust-analyzer",
    "rust-gdb",
    "rust-gdbgui",
    "rust-lldb",
    "rustc",
    "rustdoc",
    "rustfmt",
    "rustup",
];
/// Exit status of a command the daemon refused to run.
pub const EXIT_DENIED: i32 = 126;
/// Exit status when no exit status came back.
pub const EXIT_FAILED: i32 = 125;
/// JSON-RPC id of the shim's only request.
const REQUEST_ID: u64 = 1;
/// Asks git for its helper directory, which holds a second copy of git.
const GIT_EXEC_PATH_ARG: &str = "--exec-path";

/// The console tool for a binary started as `argv0`, when that name is shimmed.
#[must_use]
pub fn shim_tool(argv0: &OsStr) -> Option<&'static str> {
    let name = Path::new(argv0).file_name()?;
    SHIMS
        .iter()
        .find(|(program, _)| OsStr::new(program) == name)
        .map(|&(_, tool)| tool)
}

/// The refusal line for a binary started as `argv0`, when that name is a
/// covered program with no tool.
#[must_use]
pub fn refusal(argv0: &OsStr) -> Option<&'static str> {
    let name = Path::new(argv0).file_name()?;
    REFUSED
        .iter()
        .find(|(program, _)| OsStr::new(program) == name)
        .map(|&(_, line)| line)
}

/// What a console tool answered.
#[derive(Debug, PartialEq, Eq)]
pub struct ShimAnswer {
    /// The tool's text.
    pub text: String,
    /// Whether the daemon refused the command.
    pub denied: bool,
    /// The command's exit status, if it reported one.
    pub exit_code: Option<i32>,
}

/// Runs the shim for `tool` with the command's `args`, through the in-zone
/// MCP socket; returns the exit status.
#[cfg(unix)]
#[must_use]
pub fn run(tool: &str, args: impl Iterator<Item = OsString>) -> i32 {
    let socket =
        Path::new(ruvi_harness_sandbox::ZONE_A_MCP_DIR).join(ruvi_harness_sandbox::MCP_SOCKET_NAME);
    let answer = std::os::unix::net::UnixStream::connect(&socket)
        .map_err(|err| format!("cannot reach the harness at {}: {err}", socket.display()))
        .and_then(|stream| call(stream, tool, args));
    match answer {
        Ok(answer) => finish(&answer, &mut io::stdout(), &mut io::stderr()),
        Err(err) => {
            eprintln!("{tool} shim: {err}");
            EXIT_FAILED
        }
    }
}

/// Sends one `tools/call` for `tool` over `stream` and reads its answer. The
/// agent MCP service answers `tools/call` without a handshake.
///
/// # Errors
/// An argument that is not UTF-8, a broken stream, or a reply that is not a
/// tool result.
pub fn call<S: Read + Write>(
    mut stream: S,
    tool: &str,
    args: impl Iterator<Item = OsString>,
) -> Result<ShimAnswer, String> {
    let args: Vec<String> = args
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be UTF-8".to_owned())
        })
        .collect::<Result<_, _>>()?;
    let request = json!({
        "jsonrpc": "2.0",
        "id": REQUEST_ID,
        "method": "tools/call",
        "params": { "name": tool, "arguments": { "args": args } },
    });
    let mut line = request.to_string();
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|err| format!("cannot send the command: {err}"))?;
    let reply = read_reply(BufReader::new(stream))?;
    answer_from(&reply)
}

/// The first message whose id is the request's.
fn read_reply(mut reader: impl BufRead) -> Result<Value, String> {
    let mut line = Vec::new();
    loop {
        let bytes = match read_bounded_bytes(&mut reader, &mut line, MAX_MCP_MESSAGE_BYTES)
            .map_err(|err| format!("cannot read the answer: {err}"))?
        {
            BoundedLine::Eof => {
                return Err("the harness closed the connection without answering".to_owned());
            }
            BoundedLine::TooLong => {
                return Err(format!("answer longer than {MAX_MCP_MESSAGE_BYTES} bytes"));
            }
            BoundedLine::Line(bytes) => bytes,
        };
        let message: Value = serde_json::from_slice(bytes)
            .map_err(|err| format!("the answer is not JSON: {err}"))?;
        if message.get("id").and_then(Value::as_u64) == Some(REQUEST_ID) {
            return Ok(message);
        }
    }
}

/// Reads a `tools/call` reply.
fn answer_from(reply: &Value) -> Result<ShimAnswer, String> {
    if let Some(error) = reply.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(format!("the harness refused the call: {message}"));
    }
    let result = reply.get("result").ok_or("the answer has no result")?;
    let text = result
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .ok_or("the answer has no text")?
        .to_owned();
    let exit_code = result
        .pointer(&format!("/_meta/{}", EXIT_CODE_META.replace('/', "~1")))
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
    Ok(ShimAnswer {
        text,
        denied: result.get("isError").and_then(Value::as_bool) == Some(true),
        exit_code,
    })
}

/// Prints `answer` where the command's output would go and gives its status.
pub fn finish(answer: &ShimAnswer, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let text = answer.text.trim_end();
    let (result, status) = if answer.denied {
        (
            writeln!(stderr, "{text}").and_then(|()| stderr.flush()),
            EXIT_DENIED,
        )
    } else {
        let status = answer.exit_code.unwrap_or(EXIT_FAILED);
        (
            writeln!(stdout, "{text}").and_then(|()| stdout.flush()),
            status,
        )
    };
    // A closed stdout (`git log | head`) must not change the command's status.
    drop(result);
    status
}

/// Git's helper directory on this host, hidden in Zone A because it holds a
/// second copy of git; `None` when git is not on the daemon's `PATH`. Never
/// asks a git of the agent's own `PATH`: it runs here without a sandbox.
///
/// # Errors
/// Git is there but did not name its helper directory, so it could not be
/// hidden (the agent must not start).
pub fn git_helper_dir() -> io::Result<Option<PathBuf>> {
    helper_dir_of(std::env::var_os("PATH").as_deref())
}

fn helper_dir_of(path_var: Option<&OsStr>) -> io::Result<Option<PathBuf>> {
    let mut command = Command::new(GIT);
    command.arg(GIT_EXEC_PATH_ARG).env_clear();
    if let Some(path) = path_var {
        command.env("PATH", path);
    }
    let output = match command.output() {
        Ok(output) => output,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let dir = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    if !output.status.success() || !dir.is_absolute() {
        return Err(io::Error::other("git did not name its helper directory"));
    }
    // A directory that is not there holds no copy to hide.
    Ok(dir.is_dir().then_some(dir))
}

#[cfg(test)]
#[path = "shim_tests.rs"]
mod tests;
