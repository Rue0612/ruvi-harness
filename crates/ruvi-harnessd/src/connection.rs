//! One client connection to `daemon.sock`: requests in, answers out, and the
//! daemon's own asks and notifications back to the client while a request runs
//! (harness ADR `0004`, decision `0005`).

use std::io::{self, BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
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

/// Serves one accepted client until it hangs up.
pub fn serve_connection(supervisor: &Supervisor, stream: UnixStream) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut next_ask = 0;
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if msg.get("method").is_none() {
            // A late answer to an ask that already timed out.
            continue;
        }
        let response = {
            let mut peer = SocketPeer {
                reader: &mut reader,
                writer: &mut writer,
                next_id: &mut next_ask,
            };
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
            let mut line = String::new();
            if self.reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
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
