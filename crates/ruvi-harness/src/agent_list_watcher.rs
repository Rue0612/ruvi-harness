//! One shared, persistent `agent/list` watcher for the plugin.
//!
//! Both `TeamWaits` and `AgentsMap` subscribe to this watcher instead of
//! running independent polling loops. One on-demand background thread owns a
//! single persistent `std::os::unix::net::UnixStream`, sends sequential
//! newline-delimited JSON-RPC `agent/list` requests over `ruvi-harnessd`'s
//! persistent connection loop, and broadcasts each `Result<Running, String>`
//! snapshot over a `tokio::sync::watch` channel without adding any crate
//! dependencies.

use std::io::BufReader;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ruvi_harnessd::client::ClientError;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::agent_list_wire::{ReadOutcome, connect_socket, read_response, write_request};
use crate::agents_map_cards::Running;
use crate::home_facts::told;

/// Changes this close together show at once.
pub const GROUPED: Duration = Duration::from_millis(200);
/// How long the watcher waits to reconnect after an error or disconnect.
pub const RETRY: Duration = Duration::from_secs(5);
/// How long an open daemon connection is kept after the last subscriber drops
/// so rapid close/reopen cycles reuse it instead of stacking connections.
pub const IDLE_GRACE: Duration = Duration::from_secs(5);
/// Why there is no map with a daemon that doesn't say what agents do.
pub const OLD_DAEMON: &str =
    "this ruvi-harnessd doesn't say what agents do; update it and start it again";

/// Minimum read timeout for cooperative cancellation checks.
const MIN_READ_POLL: Duration = Duration::from_millis(10);
/// Maximum read timeout for cooperative cancellation checks.
const MAX_READ_POLL: Duration = Duration::from_millis(200);

/// Latest `agent/list` snapshot broadcast to all subscribers.
pub type Snapshot = Result<Running, String>;

/// Timing parameters for [`AgentListWatcher`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Timings {
    pub(crate) grouped: Duration,
    pub(crate) retry: Duration,
    pub(crate) idle_grace: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            grouped: GROUPED,
            retry: RETRY,
            idle_grace: IDLE_GRACE,
        }
    }
}

#[derive(Default)]
struct WatcherState {
    subscribers: usize,
    running_socket: Option<PathBuf>,
    generation: u64,
    poke: bool,
    idle_since: Option<Instant>,
    active_stream: Option<UnixStream>,
}

struct Inner {
    tx: watch::Sender<Option<Snapshot>>,
    state: Mutex<WatcherState>,
    wake: Condvar,
    timings: Timings,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, WatcherState> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_current(&self, generation: u64) -> bool {
        self.lock().generation == generation
    }

    fn subscribers(&self) -> usize {
        self.lock().subscribers
    }

    /// Atomically stops this watcher if it has been superseded or has no
    /// remaining subscribers, clearing `running_socket` under the same lock so
    /// a concurrent `subscribe` can never attach to an exiting thread.
    fn try_stop(&self, generation: u64) -> bool {
        let mut state = self.lock();
        if state.generation != generation {
            return true;
        }
        if state.subscribers == 0 {
            state.running_socket = None;
            state.active_stream = None;
            return true;
        }
        false
    }

    /// Checks whether this watcher has been superseded or its idle grace
    /// window has elapsed with zero subscribers. Atomically clears
    /// `running_socket` on stop.
    fn check_stop_or_idle(&self, generation: u64) -> bool {
        let mut state = self.lock();
        if state.generation != generation {
            return true;
        }
        if state.subscribers > 0 {
            state.idle_since = None;
            return false;
        }
        let since = *state.idle_since.get_or_insert_with(Instant::now);
        if since.elapsed() >= self.timings.idle_grace {
            state.running_socket = None;
            state.active_stream = None;
            return true;
        }
        false
    }

    fn set_active_stream(&self, generation: u64, stream: Option<UnixStream>) {
        let mut state = self.lock();
        if state.generation == generation {
            state.active_stream = stream;
        } else if let Some(stream) = stream {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn clear_if_current(&self, generation: u64) {
        let mut state = self.lock();
        if state.generation == generation {
            state.running_socket = None;
            state.active_stream = None;
        }
    }

    fn publish(&self, snapshot: Snapshot) {
        let _ = self.tx.send(Some(snapshot));
    }
}

/// Ensures `running_socket` and `active_stream` are cleared if the thread exits.
struct WatcherGuard {
    inner: Arc<Inner>,
    generation: u64,
}

impl Drop for WatcherGuard {
    fn drop(&mut self) {
        self.inner.clear_if_current(self.generation);
    }
}

/// Shared on-demand watcher for `ruvi-harnessd`'s `agent/list` snapshots.
#[derive(Clone)]
pub struct AgentListWatcher {
    inner: Arc<Inner>,
}

impl Default for AgentListWatcher {
    fn default() -> Self {
        Self::with_timings(Timings::default())
    }
}

impl AgentListWatcher {
    /// Creates a watcher with custom timing intervals (used by tests).
    pub(crate) fn with_timings(timings: Timings) -> Self {
        let (tx, _rx) = watch::channel(None);
        Self {
            inner: Arc::new(Inner {
                tx,
                state: Mutex::new(WatcherState::default()),
                wake: Condvar::new(),
                timings,
            }),
        }
    }

    /// Subscribes to `agent/list` updates from `socket`, starting the shared
    /// background watcher if one is not already running for `socket`.
    pub fn subscribe(&self, socket: PathBuf) -> AgentListSubscription {
        let (spawn_gen, old_stream) = {
            let mut state = self.inner.lock();
            state.subscribers += 1;
            state.idle_since = None;
            if state.running_socket.as_ref() == Some(&socket) {
                (None, None)
            } else {
                let old_stream = state.active_stream.take();
                if state.running_socket.is_some() {
                    let _ = self.inner.tx.send(None);
                }
                state.generation = state.generation.wrapping_add(1);
                state.running_socket = Some(socket.clone());
                (Some(state.generation), old_stream)
            }
        };
        if let Some(stream) = old_stream {
            let _ = stream.shutdown(Shutdown::Both);
        }
        if let Some(generation) = spawn_gen {
            let inner = Arc::clone(&self.inner);
            let spawn_res = std::thread::Builder::new()
                .name("agent-list-watcher".to_owned())
                .spawn(move || run_watcher(&inner, &socket, generation));
            if let Err(err) = spawn_res {
                self.inner.clear_if_current(generation);
                self.inner.publish(Err(told(&ClientError::Io(err))));
            }
        } else {
            self.inner.wake.notify_all();
        }
        AgentListSubscription {
            inner: Arc::clone(&self.inner),
            rx: self.inner.tx.subscribe(),
        }
    }

    /// Returns the latest cached `Ok(Running)` snapshot if available, or
    /// triggers and awaits an immediate fetch through the shared watcher.
    pub async fn snapshot(&self, socket: PathBuf) -> Snapshot {
        let mut sub = self.subscribe(socket);
        sub.initial().await
    }

    /// Stops any active background watcher cleanly.
    pub fn stop(&self) {
        let stream = {
            let mut state = self.inner.lock();
            state.generation = state.generation.wrapping_add(1);
            state.running_socket = None;
            state.active_stream.take()
        };
        if let Some(stream) = stream {
            let _ = stream.shutdown(Shutdown::Both);
        }
        self.inner.wake.notify_all();
    }

    /// Whether a background watcher thread is currently active (for tests).
    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.inner.lock().running_socket.is_some()
    }
}

/// Active subscription to an [`AgentListWatcher`].
///
/// Dropping the last subscription starts the idle grace timer before closing
/// the persistent daemon socket.
pub struct AgentListSubscription {
    inner: Arc<Inner>,
    rx: watch::Receiver<Option<Snapshot>>,
}

impl AgentListSubscription {
    /// Returns a cached `Ok(Running)` snapshot immediately; otherwise wakes
    /// the watcher out of any retry delay and awaits the next snapshot.
    pub async fn initial(&mut self) -> Snapshot {
        let current = self.rx.borrow_and_update().clone();
        if let Some(Ok(running)) = current {
            return Ok(running);
        }
        if current.is_some() {
            self.inner.lock().poke = true;
            self.inner.wake.notify_all();
        }
        loop {
            if self.rx.changed().await.is_err() {
                return Err("agent list watcher stopped".to_owned());
            }
            if let Some(snapshot) = self.rx.borrow_and_update().clone() {
                return snapshot;
            }
        }
    }

    /// Reads the latest cached snapshot and marks it as seen by this
    /// subscriber.
    pub fn borrow_and_mark(&mut self) -> Option<Snapshot> {
        self.rx.borrow_and_update().clone()
    }

    /// Waits until the watcher publishes a newer snapshot.
    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        self.rx.changed().await
    }

    /// Returns the latest snapshot without blocking, marking it as seen.
    pub fn latest(&mut self) -> Option<Snapshot> {
        self.rx.borrow_and_update().clone()
    }
}

impl Drop for AgentListSubscription {
    fn drop(&mut self) {
        let mut state = self.inner.lock();
        state.subscribers = state.subscribers.saturating_sub(1);
        if state.subscribers == 0 {
            state.idle_since = Some(Instant::now());
            self.inner.wake.notify_all();
        }
    }
}

fn read_poll_interval(idle_grace: Duration) -> Duration {
    idle_grace.clamp(MIN_READ_POLL, MAX_READ_POLL)
}

fn run_watcher(inner: &Arc<Inner>, socket: &Path, generation: u64) {
    let _guard = WatcherGuard {
        inner: Arc::clone(inner),
        generation,
    };
    let mut conn: Option<BufReader<UnixStream>> = None;
    let mut seen: Option<u64> = None;
    let mut next_id: u64 = 1;
    let read_poll = read_poll_interval(inner.timings.idle_grace);

    loop {
        if !inner.is_current(generation) {
            break;
        }
        if inner.subscribers() == 0 {
            if conn.is_none() {
                if inner.try_stop(generation) {
                    break;
                }
                continue;
            }
            if !wait_idle(inner, generation) {
                break;
            }
            continue;
        }

        let reader = match &mut conn {
            Some(reader) => reader,
            None => match connect_socket(socket, read_poll) {
                Ok(stream) => {
                    seen = None;
                    inner.set_active_stream(generation, stream.try_clone().ok());
                    conn.insert(BufReader::new(stream))
                }
                Err(err) => {
                    seen = None;
                    inner.publish(Err(told(&err)));
                    if !sleep_or_stop(inner, generation, inner.timings.retry, false) {
                        break;
                    }
                    continue;
                }
            },
        };

        let id = next_id;
        next_id = next_id.wrapping_add(1);
        let params = seen.map_or(Value::Null, |seen| json!({ "seen": seen }));
        let outcome = match write_request(reader.get_mut(), id, &params) {
            Ok(()) => {
                let mut should_stop = || inner.check_stop_or_idle(generation);
                read_response(reader, &mut should_stop)
            }
            Err(err) => {
                if inner.is_current(generation) {
                    ReadOutcome::Done(Err(err))
                } else {
                    ReadOutcome::Stop
                }
            }
        };

        let answer = match outcome {
            ReadOutcome::Stop => break,
            ReadOutcome::Done(answer) => answer,
        };

        let pause = match answer {
            Ok(running) => {
                seen = Some(running.seen);
                inner.publish(Ok(running));
                inner.timings.grouped
            }
            Err(err) => {
                conn = None;
                inner.set_active_stream(generation, None);
                seen = None;
                inner.publish(Err(err));
                inner.timings.retry
            }
        };

        if !sleep_or_stop(inner, generation, pause, conn.is_some()) {
            break;
        }
    }
}

/// Waits until a subscriber returns, the watcher is superseded, or
/// `idle_grace` expires. Returns `false` when the watcher has atomically
/// stopped.
fn wait_idle(inner: &Inner, generation: u64) -> bool {
    let mut state = inner.lock();
    loop {
        if state.generation != generation {
            return false;
        }
        if state.subscribers > 0 {
            state.idle_since = None;
            return true;
        }
        let since = *state.idle_since.get_or_insert_with(Instant::now);
        let Some(remaining) = inner.timings.idle_grace.checked_sub(since.elapsed()) else {
            state.running_socket = None;
            state.active_stream = None;
            return false;
        };
        let (guard, _) = inner
            .wake
            .wait_timeout(state, remaining)
            .unwrap_or_else(PoisonError::into_inner);
        state = guard;
    }
}

/// Sleeps for `delay` unless poked for an immediate retry, superseded, or
/// stopped with no active socket.
fn sleep_or_stop(inner: &Inner, generation: u64, delay: Duration, has_conn: bool) -> bool {
    let deadline = Instant::now() + delay;
    let mut state = inner.lock();
    loop {
        if state.generation != generation {
            return false;
        }
        if std::mem::take(&mut state.poke) {
            return true;
        }
        if !has_conn && state.subscribers == 0 {
            state.running_socket = None;
            state.active_stream = None;
            return false;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return true;
        };
        let (guard, _) = inner
            .wake
            .wait_timeout(state, remaining)
            .unwrap_or_else(PoisonError::into_inner);
        state = guard;
    }
}

#[cfg(test)]
#[path = "agent_list_watcher_tests.rs"]
mod tests;
