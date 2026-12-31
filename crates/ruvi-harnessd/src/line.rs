//! The line for the places of commands (decision `0123`): who finds none free
//! waits, the one that came first goes first, and a review counts as if it
//! had come [`REVIEW_AHEAD`] earlier. So nobody waits forever: whoever comes
//! later than that is behind.
//!
//! In each service only as many as could get a place look for one, and they
//! hold a ticket that the services of other projects see
//! ([`crate::places`]). The others only sleep.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::agent_stats::now_ms;
use crate::places::{NoPlace, Place, Places, Ticket};
use crate::quotas::LeaseKind;
use crate::turn_waits::Waits;

/// How much earlier than an agent's command a review's counts as having come.
pub const REVIEW_AHEAD: Duration = Duration::from_secs(5 * 60);
/// Longest an agent's command waits before the agent hears so. Its own limit
/// for one tool call may end not much later.
pub const LONGEST_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long an agent that was sent away keeps its turn.
const COMES_BACK_WITHIN: Duration = Duration::from_secs(10 * 60);
/// How long one waits before anybody is told. Most places are free sooner.
const SAY_AFTER: Duration = Duration::from_secs(1);
/// How often one that waits looks for a place and for its stop.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// Who waits for a place.
pub trait Waiter {
    /// Whether it needs none any more.
    fn left(&self) -> bool;
    /// It has waited for a moment already, and waits until this drops.
    fn waits(&self) -> Option<Waits<'_>>;
}

/// What is asked for.
#[derive(Clone, Copy, Debug)]
pub struct Wanted<'a> {
    pub kind: LeaseKind,
    /// How many places of that kind there are.
    pub max: usize,
    /// The task that asks.
    pub task: &'a str,
    /// It is the test of a review: it goes first, and waits as long as it
    /// takes.
    pub review: bool,
}

/// Why somebody that waited has no place.
#[derive(Debug, thiserror::Error)]
pub enum Left {
    #[error("it was stopped while it waited for its turn")]
    Stopped,
    #[error(
        "all the places for commands are taken, and it waited {} minutes for its turn; call it again to go on waiting, with your place in the line kept",
        LONGEST_WAIT.as_secs() / 60
    )]
    TooLong,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// When it came, in milliseconds since 1970, and a number that no other has.
type Turn = (u64, u64);

#[derive(Debug, Default)]
struct Waiting {
    last: u64,
    /// By kind, those who wait, the first one first.
    turns: BTreeSet<(LeaseKind, Turn)>,
    /// When a task that was sent away had come, and when it was sent away.
    away: BTreeMap<(LeaseKind, String), (u64, Instant)>,
}

/// Those of this service who wait for a place.
#[derive(Debug, Default)]
pub struct Line {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

/// Leaves the line when dropped, however the wait ended.
struct InLine<'a> {
    line: &'a Line,
    kind: LeaseKind,
    turn: Turn,
}

impl Drop for InLine<'_> {
    fn drop(&mut self) {
        self.line.lock().turns.remove(&(self.kind, self.turn));
        self.line.changed.notify_all();
    }
}

impl Line {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        // Every entry alone is right, so a panic leaves it usable.
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place may be free: this service gave one back.
    pub fn look_again(&self) {
        self.changed.notify_all();
    }

    /// Waits for one of `places` until it is the turn of `who`.
    ///
    /// # Errors
    /// `who` left, waited for too long, or the places can't be used.
    pub fn wait(
        &self,
        places: &Places,
        wanted: &Wanted<'_>,
        who: &dyn Waiter,
    ) -> Result<Place, Left> {
        let in_line = self.enter(wanted);
        let started = Instant::now();
        let mut ticket: Option<Ticket> = None;
        let mut said = None;
        loop {
            if who.left() {
                return Err(Left::Stopped);
            }
            if self.may_look(&in_line, wanted.max) {
                let since = in_line.turn.0;
                match places.take_in_turn(wanted.kind, wanted.max, since, &mut ticket) {
                    Ok(place) => return Ok(place),
                    // Another service has the lock for long: that may pass.
                    Err(NoPlace::Io(err)) if err.kind() != io::ErrorKind::TimedOut => {
                        return Err(err.into());
                    }
                    Err(_) => {}
                }
            }
            if said.is_none() && started.elapsed() >= SAY_AFTER {
                said = Some(who.waits());
            }
            if !wanted.review && started.elapsed() >= LONGEST_WAIT {
                self.sends_away(&in_line, wanted);
                return Err(Left::TooLong);
            }
            let waiting = self.changed.wait_timeout(self.lock(), LOOK_EVERY);
            drop(waiting);
        }
    }

    fn enter(&self, wanted: &Wanted<'_>) -> InLine<'_> {
        let now = now_ms();
        let mut waiting = self.lock();
        waiting
            .away
            .retain(|_, (_, left)| left.elapsed() < COMES_BACK_WITHIN);
        let away = waiting.away.remove(&(wanted.kind, wanted.task.to_owned()));
        let came = away.map_or(now, |(came, _)| came);
        let ahead = if wanted.review {
            u64::try_from(REVIEW_AHEAD.as_millis()).unwrap_or(u64::MAX)
        } else {
            0
        };
        waiting.last += 1;
        let turn = (came.saturating_sub(ahead), waiting.last);
        waiting.turns.insert((wanted.kind, turn));
        InLine {
            line: self,
            kind: wanted.kind,
            turn,
        }
    }

    /// Whether it is among the first `max`, so a place that gets free can be
    /// its own.
    fn may_look(&self, who: &InLine<'_>, max: usize) -> bool {
        let first = (who.kind, (0, 0));
        let waiting = self.lock();
        waiting.turns.range(first..(who.kind, who.turn)).count() < max
    }

    fn sends_away(&self, who: &InLine<'_>, wanted: &Wanted<'_>) {
        let task = (wanted.kind, wanted.task.to_owned());
        let came = (who.turn.0, Instant::now());
        self.lock().away.insert(task, came);
    }
}

#[cfg(test)]
#[path = "line_tests.rs"]
mod tests;
