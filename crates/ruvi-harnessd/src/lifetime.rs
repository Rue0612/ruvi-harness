//! What keeps the daemon alive (decision `0074`): what runs, and the Ruvis
//! that are open. Every way to end it goes through here.
//!
//! One lock covers "is anything at work", "is a Ruvi open" and "the daemon
//! leaves". So nothing starts, and no Ruvi attaches, once it was decided to
//! leave.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::agent_activity::Changes;

/// How long nobody may use the daemon before it ends by itself.
pub const UNUSED_GRACE: Duration = Duration::from_secs(30);
/// Most Ruvis that can be open.
pub const MAX_ATTACHED: usize = 64;
/// Time between two looks at the teams while no Ruvi is open.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Something that runs in the daemon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An agent's turn, or what starts one. None starts while the daemon
    /// retires.
    Turn,
    /// The user signs in. It may never end, so it keeps no daemon that
    /// nobody uses.
    SignIn,
    /// The proofs of a review. They change nothing, so an end can cut them.
    Proof,
    /// Anything short. It is never cut: it may write.
    Quick,
    /// A step on an agents' login. It is never cut either, but the daemon takes
    /// it by itself, so it keeps no daemon that nobody uses.
    Login,
    /// Only looks at the daemon, and may wait long for something to see.
    Watch,
}

/// How many kinds there are.
const KINDS: usize = Kind::Watch as usize + 1;

/// Why the daemon leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaving {
    /// Nobody uses it.
    Unused,
    /// Another one takes its place at once.
    Retired,
    /// The user stopped it.
    Stopped,
}

#[derive(Debug)]
struct State {
    running: [usize; KINDS],
    attached: usize,
    /// Ruvis were open, and the last one closed.
    left_alone: bool,
    retiring: bool,
    leaving: Option<Leaving>,
    /// Since when nobody uses it, as far as is known.
    unused_since: Instant,
}

impl State {
    const fn count(&self, kind: Kind) -> usize {
        self.running[kind as usize]
    }

    /// How much runs that a retire waits for.
    fn at_work(&self) -> usize {
        let all: usize = self.running.iter().sum();
        all - self.count(Kind::Watch)
    }
}

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Told when agents may take turns again.
    changes: Arc<Changes>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }
}

/// What the end of the daemon still has to know from outside.
pub trait Teams {
    /// Whether a team goes on without the user.
    fn can_go_on(&self) -> bool;
    /// How much is only in memory, so another daemon could not go on with it.
    fn only_here(&self) -> usize;
}

/// The life of one daemon.
#[derive(Clone, Debug)]
pub struct Lifetime(Arc<Shared>);

/// Something runs until this is dropped.
#[must_use]
#[derive(Debug)]
pub struct Busy {
    shared: Arc<Shared>,
    kind: Kind,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.shared.change(|state| {
            state.running[self.kind as usize] -= 1;
            // Neither uses it.
            if !matches!(self.kind, Kind::Watch | Kind::Login) {
                state.unused_since = Instant::now();
            }
        });
    }
}

/// A Ruvi is open until this is dropped.
#[must_use]
#[derive(Debug)]
pub struct Attached(Arc<Shared>);

impl Drop for Attached {
    fn drop(&mut self) {
        let mut dropped = false;
        self.0.change(|state| {
            state.attached -= 1;
            state.left_alone = state.attached == 0;
            state.unused_since = Instant::now();
            // Nobody is left to start the next daemon.
            if state.attached == 0 && state.leaving.is_none() {
                dropped = std::mem::take(&mut state.retiring);
            }
        });
        if dropped {
            self.0.changes.tell();
        }
    }
}

impl Lifetime {
    /// Of a daemon that just started. `changes` hears when agents may take
    /// turns again.
    #[must_use]
    pub fn new(changes: Arc<Changes>) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State {
                running: [0; KINDS],
                attached: 0,
                left_alone: false,
                retiring: false,
                leaving: None,
                unused_since: Instant::now(),
            }),
            changed: Condvar::new(),
            changes,
        }))
    }

    fn busy(&self, state: &mut State, kind: Kind) -> Busy {
        state.running[kind as usize] += 1;
        self.0.changed.notify_all();
        Busy {
            shared: Arc::clone(&self.0),
            kind,
        }
    }

    /// Something of `kind` starts. `None` when it may not: the daemon leaves,
    /// or it is a turn and the daemon retires.
    #[must_use]
    pub fn enter(&self, kind: Kind) -> Option<Busy> {
        let mut state = self.0.lock();
        let refused = state.leaving.is_some() || (state.retiring && kind == Kind::Turn);
        (!refused).then(|| self.busy(&mut state, kind))
    }

    /// Like [`Self::enter`] for a turn, but waits while the daemon retires.
    /// `None` once it leaves.
    #[must_use]
    pub fn wait_for_turn(&self) -> Option<Busy> {
        let waits = |state: &mut State| state.retiring && state.leaving.is_none();
        let waited = self.0.changed.wait_while(self.0.lock(), waits);
        let mut state = waited.unwrap_or_else(PoisonError::into_inner);
        (state.leaving.is_none()).then(|| self.busy(&mut state, Kind::Turn))
    }

    /// Whether an agent may start a turn.
    #[must_use]
    pub fn takes_turns(&self) -> bool {
        let state = self.0.lock();
        !state.retiring && state.leaving.is_none()
    }

    /// Whether it was decided to leave.
    #[must_use]
    pub fn leaves(&self) -> bool {
        self.0.lock().leaving.is_some()
    }

    /// A Ruvi opened. `None` when the daemon leaves or too many are open.
    #[must_use]
    pub fn attach(&self) -> Option<Attached> {
        let mut state = self.0.lock();
        if state.leaving.is_some() || state.attached >= MAX_ATTACHED {
            return None;
        }
        state.attached += 1;
        state.left_alone = false;
        Some(Attached(Arc::clone(&self.0)))
    }

    /// Whether the last open Ruvi closed. `false` when none was ever open.
    #[must_use]
    pub fn left_alone(&self) -> bool {
        self.0.lock().left_alone
    }

    /// Takes no new turn, and leaves once nothing runs any more, or at once
    /// with `now`. `false` when no Ruvi is open to start the next daemon.
    #[must_use]
    pub fn retire(&self, now: bool) -> bool {
        let mut state = self.0.lock();
        if state.attached == 0 {
            return false;
        }
        state.retiring = true;
        if now {
            state.leaving.get_or_insert(Leaving::Retired);
        }
        drop(state);
        self.0.changed.notify_all();
        true
    }

    /// Leaves at once.
    pub fn stop(&self) {
        self.0.change(|state| {
            state.leaving.get_or_insert(Leaving::Stopped);
        });
    }

    /// How much a retire waits for, or `None` when there is none.
    #[must_use]
    pub fn waiting_for(&self, teams: &impl Teams) -> Option<usize> {
        let state = self.0.lock();
        state.retiring.then(|| state.at_work() + teams.only_here())
    }

    /// Whether something of `kind` runs.
    #[must_use]
    pub fn runs(&self, kind: Kind) -> bool {
        self.0.lock().count(kind) > 0
    }

    /// Waits until the daemon has to leave. One that `ends_unused` also
    /// leaves after `grace` without an open Ruvi and without work.
    pub fn wait_for_end(&self, teams: &impl Teams, ends_unused: bool, grace: Duration) -> Leaving {
        let mut state = self.0.lock();
        loop {
            if let Some(leaving) = state.leaving {
                return leaving;
            }
            if state.retiring && state.at_work() == 0 && teams.only_here() == 0 {
                state.leaving = Some(Leaving::Retired);
                continue;
            }
            if ends_unused && state.attached == 0 {
                let nobodys = state.count(Kind::SignIn) + state.count(Kind::Login);
                let at_work = state.at_work() - nobodys;
                if at_work > 0 || teams.can_go_on() {
                    state.unused_since = Instant::now();
                } else if state.unused_since.elapsed() >= grace {
                    state.leaving = Some(Leaving::Unused);
                    continue;
                }
            }
            // Teams and agents change without a word to this lock.
            let looks = state.retiring || (ends_unused && state.attached == 0);
            state = if looks {
                let waited = self.0.changed.wait_timeout(state, LOOK_EVERY.min(grace));
                waited.unwrap_or_else(PoisonError::into_inner).0
            } else {
                let waited = self.0.changed.wait(state);
                waited.unwrap_or_else(PoisonError::into_inner)
            };
        }
    }

    /// Waits until a turn runs, or with `working` false until none does.
    pub fn wait_until_working(&self, working: bool) {
        let other = |state: &mut State| (state.count(Kind::Turn) > 0) != working;
        let waited = self.0.changed.wait_while(self.0.lock(), other);
        drop(waited);
    }

    /// Waits up to `longest` until nothing of `kinds` runs.
    pub fn drain(&self, kinds: &[Kind], longest: Duration) {
        let runs = |state: &mut State| kinds.iter().any(|kind| state.count(*kind) > 0);
        let waited = self
            .0
            .changed
            .wait_timeout_while(self.0.lock(), longest, runs);
        drop(waited);
    }
}

#[cfg(test)]
#[path = "lifetime_tests.rs"]
mod tests;
