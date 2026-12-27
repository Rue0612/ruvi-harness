//! Async Unix-socket JSON-RPC wire transport for [`crate::agent_list_watcher`].
//!
//! Speaks the same newline-delimited JSON-RPC 2.0 `agent/list` framing as
//! `ruvi-harnessd::client::DaemonClient` over a persistent
//! `tokio::net::UnixStream`, bounded by `MAX_DAEMON_LINE_BYTES`.

use std::io;
use std::os::unix::net::SocketAddr;
use std::path::Path;

use ruvi_harness_sandbox::unix_socket;
use ruvi_harnessd::client::ClientError;
use ruvi_harnessd::connection::MAX_DAEMON_LINE_BYTES;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::agent_list_watcher::{OLD_DAEMON, Snapshot};
use crate::home_facts::told;

/// JSON-RPC version string sent to `ruvi-harnessd`.
const JSONRPC_VERSION: &str = "2.0";
/// JSON-RPC "internal error", when the daemon's error has no code.
const INTERNAL_ERROR: i64 = -32603;

/// Connects to `path` as a non-blocking `tokio::net::UnixStream`, falling back
/// to `ruvi_harness_sandbox::unix_socket::connect` only when `path` exceeds the
/// kernel's `sun_path` length limit (decision `0025`).
pub(crate) async fn connect_socket(path: &Path) -> Result<UnixStream, ClientError> {
    let map_err = |err: io::Error| match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
            ClientError::NotRunning(path.to_path_buf())
        }
        _ => ClientError::Io(err),
    };
    if SocketAddr::from_pathname(path).is_ok() {
        return UnixStream::connect(path).await.map_err(map_err);
    }
    let path_buf = path.to_path_buf();
    let std_stream = tokio::task::spawn_blocking(move || {
        let stream = unix_socket::connect(&path_buf)?;
        stream.set_nonblocking(true)?;
        Ok::<_, io::Error>(stream)
    })
    .await
    .map_err(io::Error::other)
    .and_then(|res| res)
    .map_err(map_err)?;
    UnixStream::from_std(std_stream).map_err(map_err)
}

/// Writes one newline-delimited `agent/list` JSON-RPC request on `stream`.
pub(crate) async fn write_request(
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
        .await
        .map_err(|err| told(&ClientError::Io(err)))?;
    stream
        .flush()
        .await
        .map_err(|err| told(&ClientError::Io(err)))
}

/// Reads and parses one `agent/list` JSON-RPC response from `reader`.
pub(crate) async fn read_response(reader: &mut BufReader<UnixStream>) -> Snapshot {
    let line = match read_bounded_line_async(reader, MAX_DAEMON_LINE_BYTES).await {
        Ok(Some(line)) => line,
        Ok(None) => return Err(told(&ClientError::MalformedResponse)),
        Err(err) if err.kind() == io::ErrorKind::InvalidData => {
            return Err(told(&ClientError::MalformedResponse));
        }
        Err(err) => return Err(told(&ClientError::Io(err))),
    };
    let resp: Value =
        serde_json::from_str(line.trim()).map_err(|err| told(&ClientError::Json(err)))?;
    let result = response_result(&resp).map_err(|err| told(&err))?;
    serde_json::from_value(result).map_err(|_| OLD_DAEMON.to_owned())
}

async fn read_bounded_line_async<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return if buf.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete line from ruvi-harnessd",
                ))
            };
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > limit {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "line exceeds daemon framing limit",
                ));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            let line = String::from_utf8(buf)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            return Ok(Some(line));
        }
        let len = available.len();
        if buf.len() + len > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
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
