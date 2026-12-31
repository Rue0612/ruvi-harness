//! Thin Unix-socket JSON-RPC client for connecting to `ruvi-harnessd`
//! (`daemon.sock`).

use std::io::{self, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::bounded_line::{BoundedLine, read_bounded_line};
use ruvi_harness_sandbox::unix_socket;
use serde_json::{Value, json};

use crate::connection::MAX_DAEMON_LINE_BYTES;

/// JSON-RPC version string sent to `ruvi-harnessd`.
const JSONRPC_VERSION: &str = "2.0";
/// Single-request identifier used per short-lived socket call.
const REQUEST_ID: u64 = 1;
/// JSON-RPC "method not found", for asks this client doesn't answer.
const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC "internal error", when the daemon's error has no code.
const INTERNAL_ERROR: i64 = -32603;

/// Failure communicating with `ruvi-harnessd` over `daemon.sock`.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// No daemon is listening at the expected socket path.
    #[error("the harness's service is not running on `{0}`")]
    NotRunning(PathBuf),
    /// The daemon returned a structured JSON-RPC error response.
    #[error("{message}")]
    DaemonError {
        /// JSON-RPC error code.
        code: i64,
        /// Human-readable daemon error message.
        message: String,
    },
    /// The daemon ended, or was ended, with this call open.
    #[error("ruvi-harnessd stopped before it answered")]
    Stopped,
    /// Socket response was truncated or violated JSON-RPC framing.
    #[error("malformed response from ruvi-harnessd")]
    MalformedResponse,
    /// Underlying OS socket I/O error.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Invalid JSON payload.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Client talking to `ruvi-harnessd` over a local `0700` Unix domain socket.
#[derive(Clone, Debug)]
pub struct DaemonClient {
    socket_path: PathBuf,
}

impl DaemonClient {
    /// Creates a client targeting `socket_path`.
    #[must_use]
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
        }
    }

    /// Socket path targeted by this client.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Sends one JSON-RPC request (`method`, `params`) to `ruvi-harnessd` and
    /// returns the response `result`.
    pub fn call(&self, method: &str, params: &Value) -> Result<Value, ClientError> {
        self.call_answering(method, params, &mut |ask, _| {
            Err((
                METHOD_NOT_FOUND,
                format!("this client does not answer `{ask}`"),
            ))
        })
    }

    /// Like [`Self::call`], answering the daemon's asks (such as
    /// `agent/confirm`, harness ADR `0004`) with `on_ask` while the request
    /// runs. `on_ask` gets the ask's method and params and returns its
    /// `result`, or an error code and message.
    pub fn call_answering(
        &self,
        method: &str,
        params: &Value,
        on_ask: &mut AskHandler<'_>,
    ) -> Result<Value, ClientError> {
        self.call_streaming(method, params, on_ask, &mut |_, _| {})
    }

    /// Like [`Self::call_answering`], also passing the daemon's notifications
    /// (such as `agent/output`, harness decision `0005`) to `on_note`, in the
    /// order they arrive, before the call returns.
    pub fn call_streaming(
        &self,
        method: &str,
        params: &Value,
        on_ask: &mut AskHandler<'_>,
        on_note: &mut NoteHandler<'_>,
    ) -> Result<Value, ClientError> {
        let mut stream =
            unix_socket::connect(&self.socket_path).map_err(|err| match err.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                    ClientError::NotRunning(self.socket_path.clone())
                }
                _ => ClientError::Io(err),
            })?;

        let payload = json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": REQUEST_ID,
            "method": method,
            "params": params,
        });
        write_line(&mut stream, &payload)?;

        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream);
        loop {
            let line = match read_bounded_line(&mut reader, MAX_DAEMON_LINE_BYTES) {
                Ok(BoundedLine::Line(line)) => line,
                Ok(BoundedLine::Eof) => return Err(ClientError::Stopped),
                Ok(BoundedLine::TooLong) => return Err(ClientError::MalformedResponse),
                Err(err) if err.kind() == io::ErrorKind::ConnectionReset => {
                    return Err(ClientError::Stopped);
                }
                Err(err) => return Err(err.into()),
            };
            let msg: Value = serde_json::from_str(line.trim())?;
            match msg.get("method").and_then(Value::as_str) {
                Some(note) if msg.get("id").is_none() => {
                    on_note(note, msg.get("params").unwrap_or(&Value::Null));
                }
                Some(ask) => {
                    let ask_params = msg.get("params").cloned().unwrap_or(Value::Null);
                    let answer = match on_ask(ask, &ask_params) {
                        Ok(result) => {
                            json!({ "jsonrpc": JSONRPC_VERSION, "id": msg["id"], "result": result })
                        }
                        Err((code, message)) => json!({
                            "jsonrpc": JSONRPC_VERSION,
                            "id": msg["id"],
                            "error": { "code": code, "message": message },
                        }),
                    };
                    write_line(&mut writer, &answer)?;
                }
                None => return response_result(&msg),
            }
        }
    }
}

/// Answers one ask from the daemon: its method and params in, its `result` or
/// an error code and message out.
pub type AskHandler<'a> = dyn FnMut(&str, &Value) -> Result<Value, (i64, String)> + 'a;

/// Takes one notification from the daemon: its method and params.
pub type NoteHandler<'a> = dyn FnMut(&str, &Value) + 'a;

fn write_line(stream: &mut UnixStream, value: &Value) -> Result<(), ClientError> {
    let encoded = serde_json::to_string(value)?;
    writeln!(stream, "{encoded}")?;
    stream.flush()?;
    Ok(())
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

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
