//! The places for agents and commands of all projects (decision `0081`).
//!
//! `<shared dir>/places/<kind>-<n>` is one place. Who works holds the
//! system's lock on it, so a crash gives it back and no count can be wrong.

use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use collective::private_fs::private_options;
use ruvi_harness_sandbox::plain_file::{LastLink, open_plain_with};
use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use crate::file_lock::{FileLock, FileLockError};
use crate::quotas::LeaseKind;
use crate::shared::{SharedDir, names_in, open_or_make};

/// Directory under the shared one that holds the places.
pub(crate) const PLACES_DIR: &str = "places";
/// Most places looked at. No limit needs so many.
const MAX_PLACES: usize = 1024;
/// Longest wait for the lock when the answer is only shown.
const SHORT_WAIT: Duration = Duration::from_millis(100);

/// The places of every service.
#[derive(Clone, Debug)]
pub struct Places {
    shared: SharedDir,
    /// How many agents and commands had one when it was looked last.
    last: Arc<Mutex<(usize, usize)>>,
}

/// A place that is taken until this is dropped, or its process ends.
#[derive(Debug)]
pub struct Place {
    _lock: FileLock,
}

/// Why there is no place.
#[derive(Debug, thiserror::Error)]
pub enum NoPlace {
    /// As many as this are taken.
    #[error("{0} are taken")]
    Full(usize),
    /// Nobody knows how many are.
    #[error(transparent)]
    Io(#[from] io::Error),
}

const fn prefix(kind: LeaseKind) -> &'static str {
    match kind {
        LeaseKind::Agent => "agent-",
        LeaseKind::Command => "command-",
        LeaseKind::Small => "small-",
        LeaseKind::Tool => "tool-",
    }
}

/// Starts the name of a ticket, before its place's [`prefix`].
const TICKET: &str = "waits-";

/// Somebody who waits for a place. Its file is `waits-<kind>-<when it
/// came>-<n>`, locked while it waits, so a crash leaves nobody in the line.
#[derive(Debug)]
pub struct Ticket {
    path: PathBuf,
    /// When it came, and the number that tells it from others of that time.
    turn: (u64, usize),
    _lock: FileLock,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        // One that stays is not locked, and whoever looks next removes it.
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Places {
    /// Those in `shared`.
    #[must_use]
    pub fn new(shared: &SharedDir) -> Self {
        Self {
            shared: shared.clone(),
            last: Arc::default(),
        }
    }

    /// Takes a place while fewer than `max` are taken, by any service.
    ///
    /// # Errors
    /// All are taken, or the places can't be locked.
    pub fn take(&self, kind: LeaseKind, max: usize) -> Result<Place, NoPlace> {
        // Between the count and the lock nobody else takes one.
        let _changing = self.shared.change()?;
        ensure_private_dir(&self.shared.path().join(PLACES_DIR))?;
        self.take_after(kind, max, 0)
    }

    /// Like [`Self::take`], for who came at `since`, in milliseconds since
    /// 1970. It gets a place only when one is left for it after those who came
    /// earlier. Otherwise it has a `ticket` then, which holds its turn while
    /// the caller keeps it.
    ///
    /// # Errors
    /// As there.
    pub fn take_in_turn(
        &self,
        kind: LeaseKind,
        max: usize,
        since: u64,
        ticket: &mut Option<Ticket>,
    ) -> Result<Place, NoPlace> {
        let _changing = self.shared.change()?;
        ensure_private_dir(&self.shared.path().join(PLACES_DIR))?;
        let own = ticket.as_ref().map(|ticket| ticket.turn);
        let (ahead, free) = self.tickets_before(kind, own.unwrap_or((since, usize::MAX)))?;
        match self.take_after(kind, max, ahead) {
            Ok(place) => {
                *ticket = None;
                Ok(place)
            }
            Err(full @ NoPlace::Full(_)) => {
                if ticket.is_none() {
                    *ticket = Some(self.ticket(kind, (since, free))?);
                }
                Err(full)
            }
            err => err,
        }
    }

    fn ticket(&self, kind: LeaseKind, turn: (u64, usize)) -> io::Result<Ticket> {
        let (since, number) = turn;
        let name = format!("{TICKET}{}{since}-{number}", prefix(kind));
        let path = self.shared.path().join(PLACES_DIR).join(name);
        let lock = FileLock::take(open_or_make(&path)?).map_err(as_io)?;
        Ok(Ticket {
            path,
            turn,
            _lock: lock,
        })
    }

    /// How many wait for a place of `kind` who came before `turn`, and a
    /// number for a new ticket. Removes the tickets of who waits no more.
    fn tickets_before(&self, kind: LeaseKind, turn: (u64, usize)) -> io::Result<(usize, usize)> {
        let start = format!("{TICKET}{}", prefix(kind));
        let (mut before, mut number) = (0, 0);
        for name in names_in(&self.shared, PLACES_DIR)? {
            let Some((since, n)) = name.strip_prefix(&start).and_then(|at| at.split_once('-'))
            else {
                continue;
            };
            let (Ok(since), Ok(n)) = (since.parse::<u64>(), n.parse::<usize>()) else {
                continue;
            };
            number = number.max(n.saturating_add(1));
            if (since, n) >= turn {
                continue;
            }
            let path = self.shared.path().join(PLACES_DIR).join(&name);
            match open_plain_with(&path, private_options().write(true), LastLink::Refuse) {
                // It left just now.
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
                Ok(file) => match FileLock::take(file) {
                    Err(FileLockError::Taken) => before += 1,
                    Err(FileLockError::Io(err)) => return Err(err),
                    // Nobody makes one without the lock on all of this, so
                    // whoever had it is gone.
                    Ok(_gone) => remove(&path)?,
                },
            }
        }
        Ok((before, number))
    }

    /// Takes a place while fewer than `max` are taken or belong to the `ahead`
    /// who go first. The caller has the lock.
    fn take_after(&self, kind: LeaseKind, max: usize, ahead: usize) -> Result<Place, NoPlace> {
        let max = max.min(MAX_PLACES);
        let (taken, free) = self.look(kind)?;
        self.saw(kind, taken);
        if taken.saturating_add(ahead) >= max {
            return Err(NoPlace::Full(taken));
        }
        let lock = match free {
            Free::Held(lock) => lock,
            Free::New(number) => {
                let file = open_or_make(&self.path(kind, number))?;
                FileLock::take(file).map_err(as_io)?
            }
        };
        self.saw(kind, taken + 1);
        Ok(Place { _lock: lock })
    }

    /// How many agents and commands have one, to be shown. The last figures
    /// while the lock is not free.
    #[must_use]
    pub fn taken(&self) -> (usize, usize) {
        let look = || {
            let _changing = self.shared.change_within(SHORT_WAIT)?;
            let count = |kind| self.look(kind).map(|(taken, _)| taken);
            Ok::<_, io::Error>((count(LeaseKind::Agent)?, count(LeaseKind::Command)?))
        };
        let now = look();
        if let Ok((agents, commands)) = now {
            self.saw(LeaseKind::Agent, agents);
            self.saw(LeaseKind::Command, commands);
        }
        self.last_taken()
    }

    /// Like [`Self::taken`], when it was looked last.
    #[must_use]
    pub fn last_taken(&self) -> (usize, usize) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn saw(&self, kind: LeaseKind, taken: usize) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        match kind {
            LeaseKind::Agent => last.0 = taken,
            LeaseKind::Command => last.1 = taken,
            LeaseKind::Small | LeaseKind::Tool => {}
        }
    }

    fn path(&self, kind: LeaseKind, number: usize) -> std::path::PathBuf {
        let name = format!("{}{number}", prefix(kind));
        self.shared.path().join(PLACES_DIR).join(name)
    }

    /// How many are taken, and one that is free. Also counts those above the
    /// limit: a service may still have a higher one from before.
    fn look(&self, kind: LeaseKind) -> io::Result<(usize, Free)> {
        let names = names_in(&self.shared, PLACES_DIR)?;
        let numbers = names
            .iter()
            .filter_map(|name| name.strip_prefix(prefix(kind))?.parse::<usize>().ok());
        let numbers: BTreeSet<usize> = numbers.collect();
        if numbers.len() > MAX_PLACES {
            return Err(io::Error::other("there are too many places"));
        }
        let mut taken = 0;
        let mut free = None;
        for number in &numbers {
            match FileLock::take(open_or_make(&self.path(kind, *number))?) {
                Ok(lock) => free = free.or(Some(lock)),
                Err(FileLockError::Taken) => taken += 1,
                Err(FileLockError::Io(err)) => return Err(err),
            }
        }
        let new = (0..MAX_PLACES).find(|number| !numbers.contains(number));
        let free = free.map_or(Free::New(new.unwrap_or(MAX_PLACES)), Free::Held);
        Ok((taken, free))
    }
}

enum Free {
    /// One that was there, locked now.
    Held(FileLock),
    /// The number of one to make.
    New(usize),
}

fn remove(path: &std::path::Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

fn as_io(err: FileLockError) -> io::Error {
    match err {
        FileLockError::Io(err) => err,
        taken @ FileLockError::Taken => io::Error::other(taken.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const MAX: usize = 3;

    #[test]
    fn all_services_together_take_no_more_than_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let one = || Places::new(&SharedDir::new(tmp.path()));
        let took: Vec<Place> = thread::scope(|scope| {
            let all: Vec<_> = (0..MAX * 3)
                .map(|_| scope.spawn(|| one().take(LeaseKind::Agent, MAX).ok()))
                .collect();
            all.into_iter().filter_map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(took.len(), MAX);
        assert_eq!(one().taken(), (MAX, 0));
        let full = one().take(LeaseKind::Agent, MAX);
        assert!(matches!(full, Err(NoPlace::Full(MAX))));
        drop(took);
        assert_eq!(one().taken(), (0, 0));
        one().take(LeaseKind::Agent, MAX).unwrap();
    }

    /// The limit went down while agents work.
    #[test]
    fn a_place_above_the_limit_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let places = Places::new(&SharedDir::new(tmp.path()));
        let mut took: Vec<_> = (0..MAX)
            .map(|_| places.take(LeaseKind::Agent, MAX).unwrap())
            .collect();
        drop(took.remove(0));
        assert!(matches!(
            places.take(LeaseKind::Agent, 1),
            Err(NoPlace::Full(2))
        ));
    }

    #[test]
    fn without_a_lock_there_is_no_place() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("shared");
        std::fs::write(&file, "").unwrap();
        let places = Places::new(&SharedDir::new(&file));
        assert!(matches!(
            places.take(LeaseKind::Agent, MAX),
            Err(NoPlace::Io(_))
        ));
    }
}
