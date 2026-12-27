//! How the open Ruvis tell each other what their agents do (harness decision
//! `0083`): each listens on a socket of its own in one directory, and two of
//! them share one connection, on which each only tells. What is said is only
//! in memory, and gone when the connection ends.
//!
//! Every connection has a thread that writes and one that reads, so a Ruvi
//! that is slow or stopped holds up nobody.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use ruvi_harness_sandbox::{private_fs, unix_socket};
use ruvi_harnessd::file_lock::{FileLock, FileLockError};
use ruvi_harnessd::socket::{DaemonSocket, SocketError};

use crate::news::News;
use crate::other_ruvis_said::{MAX_MESSAGE, MOST_RUVIS, Said, There, by_project};

/// The directory of the sockets, in the plugin's data. No service sees it.
pub const RUVIS_DIR: &str = "windows";
/// Most connections: two Ruvis that start at once may make two.
const MOST_PEERS: usize = 2 * MOST_RUVIS;
/// How long one that doesn't read may keep a message waiting.
const SLOWEST: Duration = Duration::from_secs(2);
/// How long until the next look for Ruvis after one was lost.
const AGAIN: Duration = Duration::from_secs(1);
/// The least time between two messages of one Ruvi.
const GROUPED: Duration = Duration::from_millis(100);

/// The other end of a connection.
struct Peer {
    /// Which socket is its own, once known.
    slot: Option<usize>,
    stream: UnixStream,
    says: Said,
    /// It said something, so it runs and isn't stopped.
    talks: bool,
}

#[derive(Default)]
struct State {
    dir: PathBuf,
    /// Which socket is this Ruvi's, once it listens.
    slot: Option<usize>,
    /// What this Ruvi says, and how often that changed.
    says: Said,
    changes: u64,
    peers: HashMap<u64, Peer>,
    /// The number of the next peer.
    next: u64,
    /// The sockets that are being tried.
    trying: HashSet<usize>,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// Told when there is something to say, or nobody to say it to.
    turn: Condvar,
}

/// The other Ruvis of the user that have the harness.
#[derive(Clone, Default)]
pub struct OtherRuvis {
    shared: Arc<Shared>,
    /// Told when they say something else.
    news: News,
}

impl fmt::Debug for OtherRuvis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OtherRuvis").finish_non_exhaustive()
    }
}

fn socket_in(dir: &Path, slot: usize) -> PathBuf {
    dir.join(format!("{slot}.sock"))
}

/// The first place that no Ruvi has, and its socket. Who has a place holds
/// its lock, so a socket found there is of one that is gone.
fn take_place(dir: &Path) -> io::Result<(usize, FileLock, DaemonSocket)> {
    // Only the user gets in here, which is the check of who connects.
    private_fs::ensure_private_dir(dir)?;
    let mut problem = None;
    for slot in 0..MOST_RUVIS {
        let lock = File::create(dir.join(format!("{slot}.lock")))?;
        let lock = match FileLock::take(lock) {
            Ok(lock) => lock,
            Err(FileLockError::Taken) => continue,
            Err(FileLockError::Io(err)) => return Err(err),
        };
        match DaemonSocket::bind(socket_in(dir, slot)) {
            Ok(socket) => return Ok((slot, lock, socket)),
            Err(SocketError::Io(err)) => return Err(err),
            // Somebody took its lock file away, or put another file there.
            Err(err) => problem = Some(err),
        }
    }
    Err(problem.map_or_else(
        || io::Error::other(format!("{MOST_RUVIS} Ruvis tell each other already")),
        io::Error::other,
    ))
}

impl OtherRuvis {
    /// Tells `news` when the others say something else.
    pub fn new(news: News) -> Self {
        Self {
            news,
            ..Self::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the state usable.
        let state = self.shared.state.lock();
        state.unwrap_or_else(PoisonError::into_inner)
    }

    /// Listens in `dir`, and looks for the Ruvis that do so already.
    pub fn start(&self, dir: &Path) -> io::Result<()> {
        let (slot, lock, socket) = take_place(dir)?;
        {
            let mut state = self.lock();
            dir.clone_into(&mut state.dir);
            state.slot = Some(slot);
            state.says.slot = slot;
        }
        let all = self.clone();
        thread::spawn(move || {
            all.listen(&socket);
            // In this order: a socket without a lock is of nobody.
            drop(socket);
            drop(lock);
        });
        self.look();
        Ok(())
    }

    /// Leaves the others.
    pub fn close(&self) {
        let own = {
            let mut state = self.lock();
            state.closed = true;
            for peer in state.peers.values() {
                let _ = peer.stream.shutdown(Shutdown::Both);
            }
            state.slot.take().map(|slot| socket_in(&state.dir, slot))
        };
        self.shared.turn.notify_all();
        let Some(own) = own else {
            return;
        };
        // Wakes the listener, and waits until its socket is gone.
        if let Ok(mut stream) = unix_socket::connect(&own) {
            let _ = stream.set_read_timeout(Some(SLOWEST));
            let _ = stream.read(&mut [0]);
        }
    }

    /// Says `said` to the others from now on.
    pub fn say(&self, mut said: Said) {
        {
            let mut state = self.lock();
            said.slot = state.says.slot;
            if state.says == said {
                return;
            }
            state.says = said;
            state.changes += 1;
        }
        self.shared.turn.notify_all();
    }

    /// What the others say, by project and without the `own` one.
    pub fn projects(&self, own: Option<&Path>) -> BTreeMap<PathBuf, There> {
        let state = self.lock();
        by_project(state.peers.values().map(|peer| &peer.says), own)
    }

    fn listen(&self, socket: &DaemonSocket) {
        loop {
            let accepted = socket.accept_unverified();
            if self.lock().closed {
                socket.remove();
                return;
            }
            match accepted {
                Ok(stream) => {
                    let all = self.clone();
                    thread::spawn(move || all.talk(stream, None));
                }
                Err(err) => {
                    eprintln!("ruvi-harness: no other Ruvi can tell what it does: {err}");
                    thread::sleep(AGAIN);
                }
            }
        }
    }

    /// Goes to every Ruvi that this one doesn't know yet.
    fn look(&self) {
        let mut state = self.lock();
        if state.closed {
            return;
        }
        for slot in 0..MOST_RUVIS {
            let known = state.peers.values().any(|peer| peer.slot == Some(slot));
            if known || state.slot == Some(slot) || !socket_in(&state.dir, slot).exists() {
                continue;
            }
            if state.trying.insert(slot) {
                let (all, path) = (self.clone(), socket_in(&state.dir, slot));
                thread::spawn(move || {
                    let stream = unix_socket::connect(&path).ok();
                    match stream {
                        Some(stream) => all.talk(stream, Some(slot)),
                        // It is gone, and only left its socket.
                        None => _ = all.lock().trying.remove(&slot),
                    }
                });
            }
        }
    }

    /// Tells the Ruvi at the other end of `stream` and hears it, until one of
    /// them is gone.
    fn talk(&self, stream: UnixStream, slot: Option<usize>) {
        let Some(peer) = self.meet(&stream, slot) else {
            return;
        };
        if let Ok(out) = stream.try_clone() {
            let all = self.clone();
            thread::spawn(move || all.tell(peer, out));
            self.hear(peer, stream);
        }
        let closed = {
            let mut state = self.lock();
            state.peers.remove(&peer);
            state.closed
        };
        self.shared.turn.notify_all();
        self.news.tell();
        if !closed {
            // It may be there still: one that was stopped goes on.
            thread::sleep(AGAIN);
            self.look();
        }
    }

    /// The number of the new peer at the other end of `stream`, if there is
    /// room for it.
    fn meet(&self, stream: &UnixStream, slot: Option<usize>) -> Option<u64> {
        let mut state = self.lock();
        if let Some(slot) = slot {
            state.trying.remove(&slot);
        }
        if state.closed || state.peers.len() >= MOST_PEERS {
            return None;
        }
        stream.set_write_timeout(Some(SLOWEST)).ok()?;
        let peer = Peer {
            slot,
            stream: stream.try_clone().ok()?,
            says: Said::default(),
            // Who comes is told first. One that this Ruvi goes to may be
            // stopped, and would only collect what it is told.
            talks: slot.is_none(),
        };
        let number = state.next;
        state.next += 1;
        state.peers.insert(number, peer);
        Some(number)
    }

    /// Writes what this Ruvi says to `peer`, each time it changed: only the
    /// newest, whatever a slow one missed.
    fn tell(&self, peer: u64, mut out: UnixStream) {
        let mut told = None;
        loop {
            let line = {
                let same = |state: &mut State| {
                    let peer = state.peers.get(&peer);
                    peer.is_some_and(|peer| !peer.talks || told == Some(state.changes))
                };
                let turn = self.shared.turn.wait_while(self.lock(), same);
                let state = turn.unwrap_or_else(PoisonError::into_inner);
                if !state.peers.contains_key(&peer) {
                    return;
                }
                told = Some(state.changes);
                state.says.line()
            };
            let written = line.map_err(io::Error::from);
            if written.and_then(|line| out.write_all(&line)).is_err() {
                // The one that hears it ends too.
                let _ = out.shutdown(Shutdown::Both);
                return;
            }
        }
    }

    /// Takes what `peer` says until it is gone.
    fn hear(&self, peer: u64, stream: UnixStream) {
        let mut input = BufReader::new(stream);
        let mut line = Vec::new();
        loop {
            line.clear();
            let most = u64::try_from(MAX_MESSAGE).unwrap_or(u64::MAX);
            let read = input.by_ref().take(most).read_until(b'\n', &mut line);
            if read.is_err() || line.last() != Some(&b'\n') {
                let _ = input.get_ref().shutdown(Shutdown::Both);
                return;
            }
            if !self.heard(peer, Said::read(&line)) {
                return;
            }
            thread::sleep(GROUPED);
        }
    }

    /// Keeps what the peer with `number` said, or that it said nothing that
    /// can be read. `false` once it is gone.
    fn heard(&self, number: u64, said: Option<Said>) -> bool {
        {
            let mut state = self.lock();
            let Some(peer) = state.peers.get_mut(&number) else {
                return false;
            };
            if let Some(said) = &said {
                peer.slot = Some(said.slot);
            }
            let said = said.unwrap_or_default();
            let first = !std::mem::replace(&mut peer.talks, true);
            if first {
                self.shared.turn.notify_all();
            }
            if peer.says == said {
                return true;
            }
            peer.says = said;
        }
        self.news.tell();
        true
    }
}

#[cfg(test)]
#[path = "other_ruvis_tests.rs"]
mod tests;
