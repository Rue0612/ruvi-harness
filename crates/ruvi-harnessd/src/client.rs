//! Thin Unix-socket JSON-RPC client for connecting to `ruvi-harnessd`
//! (`daemon.sock`).

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// JSON-RPC version string sent to `ruvi-harnessd`.
const JSONRPC_VERSION: &str = "2.0";
/// Single-request identifier used per short-lived socket call.
const REQUEST_ID: u64 = 1;

/// Failure communicating with `ruvi-harnessd` over `daemon.sock`.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// No daemon is listening at the expected socket path.
    #[error("ruvi-harnessd is not running on `{0}` (start `ruvi-harnessd` first)")]
    NotRunning(PathBuf),
    /// The daemon returned a structured JSON-RPC error response.
    #[error("{message}")]
    DaemonError {
        /// JSON-RPC error code.
        code: i64,
        /// Human-readable daemon error message.
        message: String,
    },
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
        let mut stream =
            UnixStream::connect(&self.socket_path).map_err(|err| match err.kind() {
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
        let encoded = serde_json::to_string(&payload)?;
        writeln!(stream, "{encoded}")?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(ClientError::MalformedResponse);
        }
        let resp: Value = serde_json::from_str(line.trim())?;
        if let Some(error) = resp.get("error") {
            let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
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
}
