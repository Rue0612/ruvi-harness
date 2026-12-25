//! Per-agent MCP endpoint (harness memory design §6, Wave 1.4).
//!
//! Each agent gets its own Unix socket in a private `0700` directory that is
//! mounted read-only into that agent's Zone A at
//! [`ruvi_harness_sandbox::ZONE_A_MCP_DIR`], like its `proxy.sock`. Whoever
//! connects to it speaks as that agent: the [`McpCaller`] comes from the
//! socket, never from the request. Messages are newline-delimited JSON-RPC,
//! each at most [`MAX_MCP_MESSAGE_BYTES`]; a longer one closes the connection.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ruvi_harness_sandbox::unix_socket;
use serde_json::{Value, json};

use crate::agent_mcp_service::{AgentToolService, McpCaller};
use crate::socket::{DaemonSocket, SocketError};

/// Largest MCP message, newline excluded, an agent may send; shared with the
/// in-zone `mcp-bridge` so both ends enforce the same bound.
pub use ruvi_harness_sandbox::mcp_bridge::MAX_MCP_MESSAGE_BYTES;
/// Most connections one agent may hold open on its MCP socket at once.
pub const MAX_MCP_CONNECTIONS: usize = 4;
/// Longest the daemon waits to write an answer to a stuck agent.
pub const MCP_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// JSON-RPC error code: the message is not valid JSON.
const PARSE_ERROR: i64 = -32700;
/// JSON-RPC error code: the message is not a valid request.
const INVALID_REQUEST: i64 = -32600;

/// Open connections, by number, so [`AgentMcpServer::shutdown`] can end them.
type Connections = Arc<Mutex<BTreeMap<u64, UnixStream>>>;

/// One agent's MCP socket and the threads serving it.
pub struct AgentMcpServer {
    socket_path: PathBuf,
    shutdown: Arc<AtomicBool>,
    connections: Connections,
    accept_thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for AgentMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentMcpServer")
            .field("socket_path", &self.socket_path)
            .finish_non_exhaustive()
    }
}

/// What every connection of one server shares.
struct ServeContext {
    caller: McpCaller,
    service: Arc<dyn AgentToolService>,
    connections: Connections,
}

impl AgentMcpServer {
    /// Binds `socket_path` (`0600`, parent hardened to `0700`) for the agent
    /// `agent_id` and serves `service` on it until [`Self::shutdown`].
    pub fn start(
        socket_path: impl Into<PathBuf>,
        agent_id: &str,
        service: Arc<dyn AgentToolService>,
    ) -> Result<Self, SocketError> {
        let socket = DaemonSocket::bind(socket_path)?;
        let socket_path = socket.path().to_path_buf();
        let shutdown = Arc::new(AtomicBool::new(false));
        let connections: Connections = Arc::default();
        let ctx = Arc::new(ServeContext {
            caller: McpCaller::new(agent_id),
            service,
            connections: Arc::clone(&connections),
        });
        let stop = Arc::clone(&shutdown);
        let accept_thread = thread::spawn(move || accept_loop(&socket, &stop, &ctx));
        Ok(Self {
            socket_path,
            shutdown,
            connections,
            accept_thread: Some(accept_thread),
        })
    }

    /// The bound socket on the host.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Stops accepting, ends every open connection and removes the socket.
    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.accept_thread.take() {
            // Wakes the blocked `accept`.
            let _ = unix_socket::connect(&self.socket_path);
            let _ = handle.join();
        }
        let open = self
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for stream in open.values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for AgentMcpServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Accepts same-user connections, up to [`MAX_MCP_CONNECTIONS`] at once. The
/// socket file goes away when `socket` drops at the end.
fn accept_loop(socket: &DaemonSocket, stop: &AtomicBool, ctx: &Arc<ServeContext>) {
    let next_id = AtomicU64::new(0);
    loop {
        let accepted = socket.accept_verified();
        if stop.load(Ordering::Acquire) {
            break;
        }
        let Ok((stream, _peer)) = accepted else {
            continue;
        };
        let id = next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut open = ctx
                .connections
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if open.len() >= MAX_MCP_CONNECTIONS {
                continue;
            }
            let Ok(handle) = stream.try_clone() else {
                continue;
            };
            open.insert(id, handle);
        }
        let ctx = Arc::clone(ctx);
        thread::spawn(move || {
            serve_mcp_connection(stream, &ctx.caller, ctx.service.as_ref());
            ctx.connections
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
        });
    }
}

/// Serves one connection as `caller` until EOF, an I/O error or an
/// oversized message. Public so tests can drive it over a socket pair.
pub fn serve_mcp_connection(
    stream: UnixStream,
    caller: &McpCaller,
    service: &dyn AgentToolService,
) {
    let _ = stream.set_write_timeout(Some(MCP_WRITE_TIMEOUT));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        let Ok(read) = read_message(&mut reader, &mut line) else {
            return;
        };
        let answer = match read {
            Message::End => return,
            Message::TooLong => {
                let too_long = format!("message longer than {MAX_MCP_MESSAGE_BYTES} bytes");
                let _ = write_message(&mut writer, &error(INVALID_REQUEST, &too_long));
                let _ = writer.shutdown(Shutdown::Both);
                return;
            }
            Message::Line if line.trim_ascii().is_empty() => continue,
            Message::Line => match serde_json::from_slice::<Value>(&line) {
                Ok(message) => service.handle(caller, &message),
                Err(err) => Some(error(PARSE_ERROR, &err.to_string())),
            },
        };
        if let Some(answer) = answer
            && write_message(&mut writer, &answer).is_err()
        {
            return;
        }
    }
}

/// One read from the connection.
enum Message {
    /// A whole line (or the last bytes before EOF) is in the buffer.
    Line,
    /// The peer closed the connection.
    End,
    /// The line exceeds [`MAX_MCP_MESSAGE_BYTES`].
    TooLong,
}

/// Reads up to one newline without ever buffering more than the limit.
fn read_message(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Message> {
    // One extra byte for the newline, one more to notice an oversized line.
    let cap = u64::try_from(MAX_MCP_MESSAGE_BYTES).unwrap_or(u64::MAX) + 2;
    let read = reader.by_ref().take(cap).read_until(b'\n', line)?;
    if read == 0 {
        return Ok(Message::End);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.len() > MAX_MCP_MESSAGE_BYTES {
        return Ok(Message::TooLong);
    }
    Ok(Message::Line)
}

fn write_message(writer: &mut UnixStream, message: &Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(message).map_err(io::Error::other)?;
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

/// An error answer to a message whose id is unknown.
fn error(code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": Value::Null, "error": { "code": code, "message": message } })
}

#[cfg(test)]
#[path = "agent_mcp_tests.rs"]
mod tests;
