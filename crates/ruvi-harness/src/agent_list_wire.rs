//! Blocking Unix-socket JSON-RPC wire transport for [`crate::agent_list_watcher`].
//!
//! Speaks the same newline-delimited JSON-RPC 2.0 `agent/list` framing as
//! `ruvi_harnessd::client::DaemonClient` over a single persistent
//! `std::os::unix::net::UnixStream`, bounded by `MAX_DAEMON_LINE_BYTES`.

use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use ruvi_harness_sandbox::unix_socket;
use ruvi_harnessd::client::ClientError;
use ruvi_harnessd::connection::MAX_DAEMON_LINE_BYTES;
use serde_json::{Value, json};

use crate::agent_list_watcher::{OLD_DAEMON, Snapshot};
use crate::home_facts::told;

/// JSON-RPC version string sent to `ruvi-harnessd`.
const JSONRPC_VERSION: &str = "2.0";
/// JSON-RPC "internal error", when the daemon's error has no code.
const INTERNAL_ERROR: i64 = -32603;

/// Result of reading one response line with cooperative cancellation.
pub(crate) enum ReadOutcome {
    Done(Snapshot),
    Stop,
}

enum LineRead {
    Line(Option<String>),
    Stopped,
    Err(io::Error),
}

/// Connects to `path` as a persistent `UnixStream`, using
/// `ruvi_harness_sandbox::unix_socket::connect` so long socket paths work
/// (decision `0025`), and configures a bounded `read_timeout` for cooperative
/// stop / idle-grace checks.
pub(crate) fn connect_socket(
    path: &Path,
    read_timeout: Duration,
) -> Result<UnixStream, ClientError> {
    let map_err = |err: io::Error| match err.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => {
            ClientError::NotRunning(path.to_path_buf())
        }
        _ => ClientError::Io(err),
    };
    let stream = unix_socket::connect(path).map_err(map_err)?;
    stream
        .set_read_timeout(Some(read_timeout))
        .map_err(map_err)?;
    Ok(stream)
}

/// Writes one newline-delimited `agent/list` JSON-RPC request on `stream`.
pub(crate) fn write_request(
    stream: &mut UnixStream,
    id: u64,
    params: &Value,
) -> Result<(), String> {
    let payload = json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "method": "agent/list",
        "params": params,
    });
    let mut encoded =
        serde_json::to_string(&payload).map_err(|err| told(&ClientError::Json(err)))?;
    encoded.push('\n');
    stream
        .write_all(encoded.as_bytes())
        .map_err(|err| told(&ClientError::Io(err)))?;
    stream.flush().map_err(|err| told(&ClientError::Io(err)))
}

/// Reads and parses one `agent/list` JSON-RPC response from `reader`, checking
/// `should_stop` whenever `read_timeout` fires or the socket closes.
pub(crate) fn read_response(
    reader: &mut BufReader<UnixStream>,
    should_stop: &mut impl FnMut() -> bool,
) -> ReadOutcome {
    let line = match read_bounded_line(reader, MAX_DAEMON_LINE_BYTES, should_stop) {
        LineRead::Stopped => return ReadOutcome::Stop,
        LineRead::Line(Some(line)) => line,
        LineRead::Line(None) => {
            return ReadOutcome::Done(Err(told(&ClientError::MalformedResponse)));
        }
        LineRead::Err(err) if err.kind() == ErrorKind::InvalidData => {
            return ReadOutcome::Done(Err(told(&ClientError::MalformedResponse)));
        }
        LineRead::Err(err) => return ReadOutcome::Done(Err(told(&ClientError::Io(err)))),
    };
    let snapshot = parse_response(&line);
    ReadOutcome::Done(snapshot)
}

fn parse_response(line: &str) -> Snapshot {
    let resp: Value =
        serde_json::from_str(line.trim()).map_err(|err| told(&ClientError::Json(err)))?;
    let result = response_result(&resp).map_err(|err| told(&err))?;
    serde_json::from_value(result).map_err(|_| OLD_DAEMON.to_owned())
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    limit: usize,
    should_stop: &mut impl FnMut() -> bool,
) -> LineRead {
    let mut buf = Vec::new();
    loop {
        if should_stop() {
            return LineRead::Stopped;
        }
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if should_stop() {
                    return LineRead::Stopped;
                }
                continue;
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => {
                return if should_stop() {
                    LineRead::Stopped
                } else {
                    LineRead::Err(err)
                };
            }
        };
        if available.is_empty() {
            if should_stop() {
                return LineRead::Stopped;
            }
            return if buf.is_empty() {
                LineRead::Line(None)
            } else {
                LineRead::Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "incomplete line from ruvi-harnessd",
                ))
            };
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > limit {
                return LineRead::Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "line exceeds daemon framing limit",
                ));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            return match String::from_utf8(buf) {
                Ok(line) => LineRead::Line(Some(line)),
                Err(err) => LineRead::Err(io::Error::new(ErrorKind::InvalidData, err)),
            };
        }
        let len = available.len();
        if buf.len() + len > limit {
            return LineRead::Err(io::Error::new(
                ErrorKind::InvalidData,
                "line exceeds daemon framing limit",
            ));
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

fn response_result(resp: &Value) -> Result<Value, ClientError> {
    if let Some(error) = resp.get("error") {
        let code = error
            .get("code")
            .and_then(Value::as_i64)
            .unwrap_or(INTERNAL_ERROR);
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown daemon error")
            .to_owned();
        return Err(ClientError::DaemonError { code, message });
    }
    resp.get("result")
        .cloned()
        .ok_or(ClientError::MalformedResponse)
}
