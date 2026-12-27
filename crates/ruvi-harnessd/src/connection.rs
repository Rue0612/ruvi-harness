//! One client connection to `daemon.sock`: requests in, answers out, and the
//! daemon's own asks and notifications back to the client while a request runs
//! (harness ADR `0004`, decision `0005`).

use std::io::{self, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::bounded_line::{BoundedLine, read_bounded_line};
use serde_json::{Value, json};

use crate::peer::PeerAsk;
use crate::supervisor::{RpcError, Supervisor};

/// JSON-RPC version string on the wire.
const JSONRPC_VERSION: &str = "2.0";
/// Prefix of the ids the daemon gives its own asks, so they can't collide with
/// the client's request ids.
const ASK_ID_PREFIX: &str = "daemon-ask-";
/// The method that keeps the daemon for as long as its connection is open.
const ATTACH: &str = "daemon/attach";
/// How long one write may block on a client that is not reading before the
/// daemon drops the connection.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum bytes accepted for a single newline-delimited JSON-RPC message on
/// `daemon.sock` (4 MiB).
pub const MAX_DAEMON_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum concurrent client connections accepted on `daemon.sock`.
pub const MAX_DAEMON_CONNECTIONS: usize = 64;

/// Lock-free concurrency limiter for `daemon.sock` worker threads.
#[derive(Clone, Debug)]
pub struct ConnectionLimiter {
    active: Arc<AtomicUsize>,
    /// How many of the active ones wait for no answer.
    listening: Arc<AtomicUsize>,
    max: usize,
}

impl ConnectionLimiter {
    /// Creates a limiter permitting at most `max` simultaneous connections.
    #[must_use]
    pub fn new(max: usize) -> Self {
        Self {
            active: Arc::default(),
            listening: Arc::default(),
            max,
        }
    }

    /// Attempts to reserve one active connection slot. Returns `None` when the
    /// cap has been reached.
    #[must_use]
    pub fn try_acquire(&self) -> Option<ConnGuard> {
        let mut current = self.active.load(Ordering::Acquire);
        loop {
            if current >= self.max {
                return None;
            }
            match self.active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(ConnGuard {
                        active: Arc::clone(&self.active),
                        listening: Arc::clone(&self.listening),
                        only_listens: false,
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }

    /// Number of currently active connections.
    #[must_use]
    pub fn active(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }

    /// How many of them may still wait for an answer.
    #[must_use]
    pub fn waiting(&self) -> usize {
        let listening = self.listening.load(Ordering::Acquire);
        self.active().saturating_sub(listening)
    }
}

/// RAII guard decrementing the active connection counter on drop.
#[derive(Debug)]
pub struct ConnGuard {
    active: Arc<AtomicUsize>,
    listening: Arc<AtomicUsize>,
    only_listens: bool,
}

impl ConnGuard {
    /// The client waits for no answer any more. It keeps its place.
    fn only_listens(&mut self) {
        if !std::mem::replace(&mut self.only_listens, true) {
            self.listening.fetch_add(1, Ordering::Release);
        }
    }
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::Release);
        if self.only_listens {
            self.listening.fetch_sub(1, Ordering::Release);
        }
    }
}

/// Serves one accepted client until it hangs up or violates framing limits.
/// `place` is its place among the connections, which an open Ruvi gives back.
pub fn serve_connection(supervisor: &Supervisor, stream: UnixStream, mut place: Option<ConnGuard>) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let _ = writer.set_write_timeout(Some(WRITE_TIMEOUT));
    let mut reader = BufReader::new(stream);
    let mut next_ask = 0;
    let mut attached = None;
    loop {
        let line = match read_bounded_line(&mut reader, MAX_DAEMON_LINE_BYTES) {
            Ok(BoundedLine::Line(line)) => line,
            Ok(BoundedLine::TooLong) => {
                let _ = writer.shutdown(Shutdown::Both);
                return;
            }
            Ok(BoundedLine::Eof) | Err(_) => return,
        };
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(method) = msg.get("method") else {
            // A late answer to an ask that already timed out.
            continue;
        };
        let method = method.as_str().unwrap_or_default();
        if method == ATTACH {
            let answer = supervisor.attach().map(|(ruvi, answer)| {
                attached.get_or_insert(ruvi);
                answer
            });
            // One that comes too late stays only to hear the end, which must
            // not wait for it.
            if answer.is_ok() {
                drop(place.take());
            } else if supervisor.leaves()
                && let Some(place) = &mut place
            {
                place.only_listens();
            }
            if write_line(&mut writer, &answer_to(&msg, answer)).is_err() {
                return;
            }
            continue;
        }
        // Until the answer is written: a daemon that ends must not cut it.
        let entered = supervisor.enter(method);
        let response = match &entered {
            Ok(_busy) => {
                let mut peer = SocketPeer::new(&mut reader, &mut writer, &mut next_ask);
                supervisor.handle_request_with(&msg, Some(&mut peer))
            }
            Err(refused) => Some(answer_to(&msg, Err(refused.clone()))),
        };
        if let Some(response) = response
            && write_line(&mut writer, &response).is_err()
        {
            return;
        }
    }
}

/// The answer to the request `msg`.
fn answer_to(msg: &Value, answer: Result<Value, RpcError>) -> Value {
    let id = msg.get("id").cloned().unwrap_or_default();
    match answer {
        Ok(result) => json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": result }),
        Err((code, message)) => json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "error": { "code": code, "message": message },
        }),
    }
}

/// Writes one message. A failed write may leave half a line behind, so it
/// closes the connection: later writes then fail at once.
fn write_line(writer: &mut UnixStream, value: &Value) -> io::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    writer.write_all(line.as_bytes()).inspect_err(|_| {
        let _ = writer.shutdown(Shutdown::Both);
    })
}

/// The client end of a connection, borrowed while one request runs.
pub struct SocketPeer<'a> {
    reader: &'a mut BufReader<UnixStream>,
    writer: &'a mut UnixStream,
    next_id: &'a mut u64,
}

impl<'a> SocketPeer<'a> {
    /// Wraps a connection's reader and writer.
    pub fn new(
        reader: &'a mut BufReader<UnixStream>,
        writer: &'a mut UnixStream,
        next_id: &'a mut u64,
    ) -> Self {
        // macOS refuses once the client has closed its end; writes then fail
        // at once anyway.
        let _ = writer.set_write_timeout(Some(WRITE_TIMEOUT));
        Self {
            reader,
            writer,
            next_id,
        }
    }

    fn await_answer(&mut self, id: &str, deadline: Instant) -> Option<Value> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            // macOS refuses a timeout once the client has closed its end;
            // the read below then returns the buffered lines and EOF.
            let _ = self.reader.get_ref().set_read_timeout(Some(remaining));
            let line = match read_bounded_line(self.reader, MAX_DAEMON_LINE_BYTES).ok()? {
                BoundedLine::Line(line) => line,
                BoundedLine::Eof | BoundedLine::TooLong => return None,
            };
            let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            // Anything but the answer (a new request, an old answer) is
            // dropped: the client waits for its own request to finish.
            if msg.get("method").is_none() && msg.get("id").and_then(Value::as_str) == Some(id) {
                return msg.get("result").cloned();
            }
        }
    }
}

impl PeerAsk for SocketPeer<'_> {
    fn ask(&mut self, method: &str, params: &Value, timeout: Duration) -> Option<Value> {
        *self.next_id += 1;
        let id = format!("{ASK_ID_PREFIX}{}", self.next_id);
        let request = json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "method": method,
            "params": params,
        });
        write_line(self.writer, &request).ok()?;
        let answer = self.await_answer(&id, Instant::now() + timeout);
        let _ = self.reader.get_ref().set_read_timeout(None);
        answer
    }

    fn notify(&mut self, method: &str, params: &Value) {
        let note = json!({
            "jsonrpc": JSONRPC_VERSION,
            "method": method,
            "params": params,
        });
        // A lost client only loses its live view; the turn goes on.
        let _ = write_line(self.writer, &note);
    }
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
