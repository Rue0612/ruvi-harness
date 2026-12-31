//! Bounded newline-delimited JSON-RPC 2.0 transport over child stdin/stdout.
//!
//! Enforces strict frame caps (`MAX_JSONRPC_LINE_BYTES`) to prevent memory
//! exhaustion from malicious or corrupted agents, rejects JSON-RPC batch
//! arrays per ACP security guidance, and cleanly kills/reaps subprocesses on
//! drop or timeout.

use std::io::{self, BufReader, Read, Write};
use std::process::{ChildStdin, ExitStatus};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::bounded_line::{BoundedLine, read_bounded_line};
use ruvi_harness_sandbox::{Launch, Output, Pipes, Running};
use serde_json::{Value, json};

use super::BackendError;
use crate::turn_waits::TurnWaits;

/// Maximum permitted bytes for a single newline-delimited JSON-RPC message
/// (4 MiB). Prevents unbounded allocation on hostile agent stdout.
pub const MAX_JSONRPC_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum buffered JSON-RPC frames waiting between the child stdout reader
/// thread and the turn loop. Backpressure blocks a flooding child on its pipe
/// rather than letting it OOM Zone B.
pub const MAX_PENDING_STDIO_LINES: usize = 64;
/// Default wall-clock timeout waiting for one backend RPC response.
pub const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(30);
/// JSON-RPC version string.
pub const JSONRPC_VERSION: &str = "2.0";
/// JSON-RPC fallback internal error code when an error object omits `code`.
const RPC_INTERNAL_ERROR: i64 = -32603;
/// Graceful exit wait window before forcing `SIGKILL`/terminate on shutdown.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(150);
/// Polling interval during graceful shutdown check.
const SHUTDOWN_POLL: Duration = Duration::from_millis(15);

#[derive(Debug)]
enum ReaderOutcome {
    FrameTooLarge,
    Protocol(String),
    Io(io::Error),
}

/// Write handle passed to incoming-message handlers during `call_with_handler`
/// so client-side replies can be sent mid-turn without borrow conflicts.
///
/// Clones share the child's stdin, so another thread can send a notification
/// (such as a cancel) while a call is waiting for its response.
#[derive(Clone)]
pub struct RpcWriter(Arc<Mutex<Input>>);

/// The child's stdin.
struct Input {
    /// `None` once it is closed.
    stdin: Option<ChildStdin>,
    /// Lines kept back until the turn that starts has its prompt written.
    /// `None` when nothing is.
    held: Option<Vec<String>>,
}

impl Input {
    fn write(&mut self, line: &str) -> Result<(), BackendError> {
        let stdin = self.stdin.as_mut().ok_or(BackendError::TransportClosed)?;
        writeln!(stdin, "{line}")?;
        Ok(stdin.flush()?)
    }
}

/// Forgets what was kept back for a turn, once dropped.
pub struct HeldBack(RpcWriter);

impl Drop for HeldBack {
    fn drop(&mut self) {
        self.0.lock().held = None;
    }
}

impl RpcWriter {
    fn lock(&self) -> MutexGuard<'_, Input> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A turn starts: a cancel from now on waits until its prompt is written.
    /// An agent ignores one that comes before.
    pub(super) fn hold_back(&self) -> HeldBack {
        self.lock().held = Some(Vec::new());
        HeldBack(self.clone())
    }

    /// Writes a notification about the turn in flight, after its prompt.
    pub(super) fn notify_turn(&self, method: &str, params: &Value) -> Result<(), BackendError> {
        let line = serde_json::to_string(&notification(method, params))?;
        let mut input = self.lock();
        if input.stdin.is_some()
            && let Some(held) = &mut input.held
        {
            held.push(line);
            return Ok(());
        }
        input.write(&line)
    }

    /// Writes the prompt of a turn, and what waited for it.
    fn write_prompt(&self, request: &Value) -> Result<(), BackendError> {
        let line = serde_json::to_string(request)?;
        let mut input = self.lock();
        input.write(&line)?;
        for line in input.held.take().unwrap_or_default() {
            input.write(&line)?;
        }
        Ok(())
    }

    /// Writes a JSON-RPC notification (no `id`) to the child process.
    pub fn send_notification(&mut self, method: &str, params: &Value) -> Result<(), BackendError> {
        self.write_json(&notification(method, params))
    }

    /// Writes a successful JSON-RPC response matching an incoming request `id`.
    pub fn send_response(&mut self, id: &Value, result: &Value) -> Result<(), BackendError> {
        let payload = json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "result": result,
        });
        self.write_json(&payload)
    }

    /// Writes a JSON-RPC error response matching an incoming request `id`.
    pub fn send_error(&mut self, id: &Value, code: i64, message: &str) -> Result<(), BackendError> {
        let payload = json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "error": { "code": code, "message": message },
        });
        self.write_json(&payload)
    }

    fn write_json(&mut self, value: &Value) -> Result<(), BackendError> {
        let line = serde_json::to_string(value)?;
        self.lock().write(&line)
    }

    /// Drops the child's stdin handle so it observes EOF immediately.
    pub(crate) fn close(&mut self) {
        let taken = self.lock().stdin.take();
        drop(taken);
    }
}

fn notification(method: &str, params: &Value) -> Value {
    json!({ "jsonrpc": JSONRPC_VERSION, "method": method, "params": params })
}

/// The child process. Clones share it, so another thread can kill it while a
/// call is waiting for its response.
#[derive(Clone)]
pub struct AgentProcess(Arc<Mutex<Running>>);

impl AgentProcess {
    fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        self.lock().try_wait()
    }

    /// Kills and reaps the child, unless it was reaped already.
    pub fn kill(&self) {
        let mut child = self.lock();
        let _ = child.kill();
        let _ = child.wait();
    }

    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Hardened stdio JSON-RPC 2.0 session wrapping a child subprocess.
pub struct StdioJsonRpc {
    process: AgentProcess,
    writer: RpcWriter,
    rx: Option<Receiver<Result<Value, ReaderOutcome>>>,
    reader: Option<JoinHandle<()>>,
    next_id: u64,
    timeout: Duration,
}

impl StdioJsonRpc {
    /// Starts `program` with piped stdin/stdout, sending its stderr to `stderr`
    /// (such as a log file), and a bounded reader thread.
    pub fn spawn(
        program: &mut dyn Launch,
        timeout: Duration,
        stderr: Output,
    ) -> Result<Self, BackendError> {
        let pipes = Pipes {
            stdin: true,
            stdout: Output::Pipe,
            stderr,
        };
        let mut child = program.launch(pipes).map_err(BackendError::SpawnFailed)?;
        let stdin = child.stdin.take().ok_or(BackendError::TransportClosed)?;
        let stdout = child.stdout.take().ok_or(BackendError::TransportClosed)?;

        let (tx, rx) = mpsc::sync_channel(MAX_PENDING_STDIO_LINES);
        let reader = thread::spawn(move || read_stdout_loop(stdout, &tx));

        Ok(Self {
            process: AgentProcess(Arc::new(Mutex::new(child))),
            writer: RpcWriter(Arc::new(Mutex::new(Input {
                stdin: Some(stdin),
                held: None,
            }))),
            rx: Some(rx),
            reader: Some(reader),
            next_id: 1,
            timeout,
        })
    }

    /// Sends one JSON-RPC notification to the child process.
    pub fn send_notification(&mut self, method: &str, params: &Value) -> Result<(), BackendError> {
        self.writer.send_notification(method, params)
    }

    /// A writer sharing this session's stdin, usable from another thread while
    /// a call is in flight (for example to send a cancel notification).
    #[must_use]
    pub fn writer(&self) -> RpcWriter {
        self.writer.clone()
    }

    /// The child process, which another thread can kill while a call is in
    /// flight.
    #[must_use]
    pub fn process(&self) -> AgentProcess {
        self.process.clone()
    }

    /// Sends a JSON-RPC request and processes any intermediate incoming
    /// notifications/requests through `on_incoming` until the response matching
    /// our request `id` arrives or the session's wall-clock timeout expires.
    pub fn call_with_handler(
        &mut self,
        method: &str,
        params: &Value,
        on_incoming: impl FnMut(&mut RpcWriter, &Value) -> Result<(), BackendError>,
    ) -> Result<Value, BackendError> {
        let (id, request) = self.next_request(method, params);
        let written = self.writer.write_json(&request);
        written.map_err(|err| self.explain_exit(err))?;
        let timeout = self.timeout;
        self.answer_to(id, method, || timeout, on_incoming)
    }

    /// [`Self::call_with_handler`] for the prompt of a turn, which has its own
    /// wall-clock `timeout`, longer by what is spent in `waits`. A cancel that
    /// waited for it goes right after.
    pub fn call_turn(
        &mut self,
        method: &str,
        params: &Value,
        (timeout, waits): (Duration, &TurnWaits),
        on_incoming: impl FnMut(&mut RpcWriter, &Value) -> Result<(), BackendError>,
    ) -> Result<Value, BackendError> {
        let (id, request) = self.next_request(method, params);
        let written = self.writer.write_prompt(&request);
        written.map_err(|err| self.explain_exit(err))?;
        let waited_before = waits.total();
        let limit = || timeout + waits.total().saturating_sub(waited_before);
        self.answer_to(id, method, limit, on_incoming)
    }

    fn next_request(&mut self, method: &str, params: &Value) -> (u64, Value) {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let request = json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "method": method,
            "params": params,
        });
        (id, request)
    }

    /// Waits for the response to request `id`, for up to `limit`, which may grow
    /// meanwhile.
    fn answer_to(
        &mut self,
        id: u64,
        method: &str,
        limit: impl Fn() -> Duration,
        mut on_incoming: impl FnMut(&mut RpcWriter, &Value) -> Result<(), BackendError>,
    ) -> Result<Value, BackendError> {
        let started = Instant::now();
        loop {
            let remaining = limit().saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(BackendError::Timeout {
                    method: method.to_owned(),
                });
            }
            let Some(rx) = self.rx.as_ref() else {
                return Err(self.explain_exit(BackendError::TransportClosed));
            };
            let msg = match rx.recv_timeout(remaining) {
                Ok(Ok(val)) => val,
                Ok(Err(ReaderOutcome::FrameTooLarge)) => {
                    return Err(BackendError::FrameTooLarge {
                        limit: MAX_JSONRPC_LINE_BYTES,
                    });
                }
                Ok(Err(ReaderOutcome::Protocol(msg))) => return Err(BackendError::Protocol(msg)),
                Ok(Err(ReaderOutcome::Io(err))) => return Err(BackendError::Io(err)),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.explain_exit(BackendError::TransportClosed));
                }
            };

            if is_matching_response(&msg, id) {
                if let Some(error) = msg.get("error") {
                    let code = error
                        .get("code")
                        .and_then(Value::as_i64)
                        .unwrap_or(RPC_INTERNAL_ERROR);
                    let err_msg = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown agent error")
                        .to_owned();
                    return Err(BackendError::RpcError {
                        code,
                        message: err_msg,
                    });
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            on_incoming(&mut self.writer, &msg).map_err(|err| self.explain_exit(err))?;
        }
    }

    /// Turns a broken pipe or a closed transport into
    /// [`BackendError::AgentExited`] when the child has exited, reaping it and
    /// logging the exit on the daemon's stderr. Any other error is returned
    /// unchanged.
    fn explain_exit(&mut self, err: BackendError) -> BackendError {
        let lost_child = match &err {
            BackendError::TransportClosed => true,
            BackendError::Io(io_err) => io_err.kind() == io::ErrorKind::BrokenPipe,
            _ => false,
        };
        if !lost_child {
            return err;
        }
        let Some(status) = wait_for_exit(&self.process) else {
            return err;
        };
        let status = status.to_string();
        eprintln!("ruvi-harnessd: agent exited ({status})");
        BackendError::AgentExited { status }
    }

    /// Closes stdin, waits briefly for clean exit, and kills/reaps the child if
    /// still running.
    pub fn shutdown(&mut self) -> Result<(), BackendError> {
        self.writer.close();
        // Drop the receiver before joining so a reader thread blocked on a full
        // bounded channel wakes up immediately instead of deadlocking shutdown.
        drop(self.rx.take());
        if wait_for_exit(&self.process).is_none() {
            self.process.kill();
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        Ok(())
    }
}

impl Drop for StdioJsonRpc {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// The child's exit status, waiting up to [`SHUTDOWN_GRACE`] for a child that
/// closed its pipes to finish exiting; `None` while it is still running.
fn wait_for_exit(child: &AgentProcess) -> Option<ExitStatus> {
    let wait_until = Instant::now() + SHUTDOWN_GRACE;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < wait_until => thread::sleep(SHUTDOWN_POLL),
            Ok(None) | Err(_) => return None,
        }
    }
}

fn is_matching_response(msg: &Value, expected_id: u64) -> bool {
    msg.get("method").is_none() && msg.get("id").and_then(Value::as_u64) == Some(expected_id)
}

fn read_stdout_loop<R: Read>(stdout: R, tx: &mpsc::SyncSender<Result<Value, ReaderOutcome>>) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_bounded_line(&mut reader, MAX_JSONRPC_LINE_BYTES) {
            Ok(BoundedLine::Eof) => break,
            Ok(BoundedLine::TooLong) => {
                let _ = tx.send(Err(ReaderOutcome::FrameTooLarge));
                break;
            }
            Ok(BoundedLine::Line(line)) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed: Value = match serde_json::from_str(trimmed) {
                    Ok(Value::Object(map)) => Value::Object(map),
                    Ok(Value::Array(_)) => {
                        let _ = tx.send(Err(ReaderOutcome::Protocol(
                            "JSON-RPC batch arrays are forbidden".to_owned(),
                        )));
                        break;
                    }
                    Ok(_) => {
                        let _ = tx.send(Err(ReaderOutcome::Protocol(
                            "expected JSON-RPC object frame".to_owned(),
                        )));
                        break;
                    }
                    Err(err) => {
                        let _ = tx.send(Err(ReaderOutcome::Protocol(err.to_string())));
                        break;
                    }
                };
                if tx.send(Ok(parsed)).is_err() {
                    break;
                }
            }
            Err(err) => {
                let _ = tx.send(Err(ReaderOutcome::Io(err)));
                break;
            }
        }
    }
}

#[cfg(test)]
#[path = "stdio_tests.rs"]
mod tests;
