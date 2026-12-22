//! One client connection to `daemon.sock`: requests in, answers out, and the
//! daemon's own asks and notifications back to the client while a request runs
//! (harness ADR `0004`, decision `0005`).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::peer::PeerAsk;
use crate::supervisor::Supervisor;

/// JSON-RPC version string on the wire.
const JSONRPC_VERSION: &str = "2.0";
/// Prefix of the ids the daemon gives its own asks, so they can't collide with
/// the client's request ids.
const ASK_ID_PREFIX: &str = "daemon-ask-";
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
    max: usize,
}

impl ConnectionLimiter {
    /// Creates a limiter permitting at most `max` simultaneous connections.
    #[must_use]
    pub fn new(max: usize) -> Self {
        Self {
            active: Arc::new(AtomicUsize::new(0)),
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
                Ok(_) => return Some(ConnGuard(Arc::clone(&self.active))),
                Err(observed) => current = observed,
            }
        }
    }

    /// Number of currently active connections.
    #[must_use]
    pub fn active(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }
}

/// RAII guard decrementing the active connection counter on drop.
#[derive(Debug)]
pub struct ConnGuard(Arc<AtomicUsize>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Outcome of reading one bounded newline-delimited line.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BoundedLine {
    /// Complete line (trailing `\n` stripped).
    Line(String),
    /// Peer closed the stream cleanly before any bytes arrived.
    Eof,
    /// Line exceeded `max_bytes` before reaching `\n`.
    TooLong,
}

/// Reads a single newline-delimited UTF-8 line without buffering more than
/// `max_bytes + 2` bytes.
pub(crate) fn read_bounded_line(
    reader: &mut impl BufRead,
    max_bytes: usize,
) -> io::Result<BoundedLine> {
    let mut raw = Vec::new();
    let cap = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(2);
    let read = reader.by_ref().take(cap).read_until(b'\n', &mut raw)?;
    if read == 0 {
        return Ok(BoundedLine::Eof);
    }
    if raw.last() == Some(&b'\n') {
        raw.pop();
    }
    if raw.len() > max_bytes {
        return Ok(BoundedLine::TooLong);
    }
    let text =
        String::from_utf8(raw).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(BoundedLine::Line(text))
}

/// Serves one accepted client until it hangs up or violates framing limits.
pub fn serve_connection(supervisor: &Supervisor, stream: UnixStream) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let _ = writer.set_write_timeout(Some(WRITE_TIMEOUT));
    let mut reader = BufReader::new(stream);
    let mut next_ask = 0;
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
        if msg.get("method").is_none() {
            // A late answer to an ask that already timed out.
            continue;
        }
        let response = {
            let mut peer = SocketPeer::new(&mut reader, &mut writer, &mut next_ask);
            supervisor.handle_request_with(&msg, Some(&mut peer))
        };
        if let Some(response) = response
            && write_line(&mut writer, &response).is_err()
        {
            return;
        }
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
