//! One shared, persistent async `agent/list` watcher for the plugin.
//!
//! Both `TeamWaits` and `AgentsMap` subscribe to this watcher instead of
//! running independent polling loops. One `tokio::net::UnixStream` sends
//! sequential newline-delimited JSON-RPC `agent/list` requests over
//! `ruvi-harnessd`'s persistent connection loop and broadcasts each
//! `Result<Running, String>` snapshot over a `tokio::sync::watch` channel.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::net::UnixStream;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use crate::agent_list_wire::{connect_socket, read_response, write_request};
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
}

struct Inner {
    tx: watch::Sender<Option<Snapshot>>,
    state: Mutex<WatcherState>,
    wake: Notify,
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

    fn take_poke(&self) -> bool {
        std::mem::take(&mut self.lock().poke)
    }

    /// Atomically stops this watcher if it has been superseded or has no
    /// remaining subscribers, clearing `running_socket` under the same lock so
    /// a concurrent `subscribe` can never attach to an exiting task.
    fn try_stop(&self, generation: u64) -> bool {
        let mut state = self.lock();
        if state.generation != generation {
            return true;
        }
        if state.subscribers == 0 {
            state.running_socket = None;
            return true;
        }
        false
    }

    fn clear_if_current(&self, generation: u64) {
        let mut state = self.lock();
        if state.generation == generation {
            state.running_socket = None;
        }
    }

    fn publish(&self, snapshot: Snapshot) {
        let _ = self.tx.send(Some(snapshot));
    }
}

/// Ensures `running_socket` is cleared even if the watcher task is aborted.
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
                wake: Notify::new(),
                timings,
            }),
        }
    }

    /// Subscribes to `agent/list` updates from `socket`, starting the shared
    /// background watcher if one is not already running for `socket`.
    pub fn subscribe(&self, socket: PathBuf) -> AgentListSubscription {
        let spawn_gen = {
            let mut state = self.inner.lock();
            state.subscribers += 1;
            if state.running_socket.as_ref() == Some(&socket) {
                None
            } else {
                if state.running_socket.is_some() {
                    let _ = self.inner.tx.send(None);
                }
                state.generation = state.generation.wrapping_add(1);
                state.running_socket = Some(socket.clone());
                Some(state.generation)
            }
        };
        if let Some(generation) = spawn_gen {
            tokio::spawn(run_watcher(Arc::clone(&self.inner), socket, generation));
        } else {
            self.inner.wake.notify_one();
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

    /// Stops any active background watcher task cleanly.
    pub fn stop(&self) {
        let mut state = self.inner.lock();
        state.generation = state.generation.wrapping_add(1);
        state.running_socket = None;
        drop(state);
        self.inner.wake.notify_one();
    }

    /// Whether a background watcher task is currently active (for tests).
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
            self.inner.wake.notify_one();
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
            self.inner.wake.notify_one();
        }
    }
}

enum ReadOutcome {
    Done(Snapshot),
    Stop,
}

async fn run_watcher(inner: Arc<Inner>, socket: PathBuf, generation: u64) {
    let _guard = WatcherGuard {
        inner: Arc::clone(&inner),
        generation,
    };
    let mut conn: Option<BufReader<UnixStream>> = None;
    let mut seen: Option<u64> = None;
    let mut next_id: u64 = 1;
    let mut idle_deadline: Option<Instant> = None;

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
            let deadline =
                *idle_deadline.get_or_insert_with(|| Instant::now() + inner.timings.idle_grace);
            if !wait_idle(&inner, generation, deadline).await {
                break;
            }
            idle_deadline = None;
            continue;
        }
        idle_deadline = None;

        let reader = match &mut conn {
            Some(reader) => reader,
            None => match connect_socket(&socket).await {
                Ok(stream) => {
                    seen = None;
                    conn.insert(BufReader::new(stream))
                }
                Err(err) => {
                    seen = None;
                    inner.publish(Err(told(&err)));
                    if !sleep_or_stop(&inner, generation, inner.timings.retry, false).await {
                        break;
                    }
                    continue;
                }
            },
        };

        let id = next_id;
        next_id = next_id.wrapping_add(1);
        let params = seen.map_or(Value::Null, |seen| json!({ "seen": seen }));
        let outcome = match write_request(reader.get_mut(), id, &params).await {
            Ok(()) => {
                read_response_with_idle_grace(reader, &inner, generation, &mut idle_deadline).await
            }
            Err(err) => ReadOutcome::Done(Err(err)),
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
                seen = None;
                inner.publish(Err(err));
                inner.timings.retry
            }
        };

        if !sleep_or_stop(&inner, generation, pause, conn.is_some()).await {
            break;
        }
    }
}

/// Waits until a subscriber returns, the watcher is superseded, or `deadline`
/// expires. Returns `false` when the watcher has atomically stopped.
async fn wait_idle(inner: &Inner, generation: u64, deadline: Instant) -> bool {
    loop {
        if !inner.is_current(generation) {
            return false;
        }
        if inner.subscribers() > 0 {
            return true;
        }
        tokio::select! {
            () = inner.wake.notified() => {}
            () = tokio::time::sleep_until(deadline) => {
                if inner.try_stop(generation) {
                    return false;
                }
                return true;
            }
        }
    }
}

/// Sleeps for `delay` unless poked for an immediate retry, superseded, or
/// stopped with no active socket.
async fn sleep_or_stop(inner: &Inner, generation: u64, delay: Duration, has_conn: bool) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        if !inner.is_current(generation) {
            return false;
        }
        if inner.take_poke() {
            return true;
        }
        if !has_conn && inner.subscribers() == 0 && inner.try_stop(generation) {
            return false;
        }
        tokio::select! {
            () = inner.wake.notified() => {}
            () = tokio::time::sleep_until(deadline) => return true,
        }
    }
}

async fn read_response_with_idle_grace(
    reader: &mut BufReader<UnixStream>,
    inner: &Inner,
    generation: u64,
    idle_deadline: &mut Option<Instant>,
) -> ReadOutcome {
    let read_fut = read_response(reader);
    tokio::pin!(read_fut);
    loop {
        if !inner.is_current(generation) {
            return ReadOutcome::Stop;
        }
        if inner.subscribers() > 0 {
            *idle_deadline = None;
            tokio::select! {
                res = &mut read_fut => return ReadOutcome::Done(res),
                () = inner.wake.notified() => {}
            }
        } else {
            let deadline =
                *idle_deadline.get_or_insert_with(|| Instant::now() + inner.timings.idle_grace);
            tokio::select! {
                res = &mut read_fut => return ReadOutcome::Done(res),
                () = inner.wake.notified() => {}
                () = tokio::time::sleep_until(deadline) => {
                    if inner.try_stop(generation) {
                        return ReadOutcome::Stop;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "agent_list_watcher_tests.rs"]
mod tests;
