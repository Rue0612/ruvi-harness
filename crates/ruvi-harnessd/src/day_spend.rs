//! What all agents of all projects spent together, counted for one day
//! (decisions `0074` and `0081`).
//!
//! The daemon ends when every Ruvi closed, so the count is on disk: closing
//! Ruvi must not clear a limit. Each project has a service of its own, and all
//! add to the same count. It goes back to zero with the first thing
//! the user asks for on a later day. Midnight alone clears nothing, so a
//! team that works at night never gets a second budget.

use std::cmp::Ordering;
use std::io;
use std::mem;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::computer;
use crate::shared::{Changing, SharedDir, say};

/// The file, in the shared folder.
const SPEND_FILE: &str = "day-spend.json";
/// The system's own program for the user's date: the standard library knows
/// no time zones.
const DATE_PROGRAM: &str = "date";
const ISO_DAY: &str = "+%Y-%m-%d";
const ISO_DAY_LEN: usize = 10;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Days of an era of the Gregorian calendar, 400 years, and the days from its
/// start to 1970.
const ERA_DAYS: u64 = 146_097;
const DAYS_BEFORE_1970: u64 = 719_468;

/// What an agent spent at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Amount {
    /// Tokens that count towards a limit.
    pub tokens: u64,
    /// Tokens read again from the provider's cache. They only count in the
    /// cost (decision `0094`).
    pub cached_tokens: u64,
    /// The cost, in millionths of a dollar.
    pub cost_micros: u64,
}

impl Amount {
    /// An amount with nothing from a cache.
    #[must_use]
    pub const fn new(tokens: u64, cost_micros: u64) -> Self {
        Self {
            tokens,
            cached_tokens: 0,
            cost_micros,
        }
    }

    /// Adds `more`; a figure that would not fit stays at the highest.
    pub const fn add(&mut self, more: Self) {
        self.tokens = self.tokens.saturating_add(more.tokens);
        self.cached_tokens = self.cached_tokens.saturating_add(more.cached_tokens);
        self.cost_micros = self.cost_micros.saturating_add(more.cost_micros);
    }

    const fn is_nothing(self) -> bool {
        self.tokens == 0 && self.cached_tokens == 0 && self.cost_micros == 0
    }
}

/// What was spent since the first use of `day`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spent {
    /// `YYYY-MM-DD`, or empty before the first use.
    pub day: String,
    /// Tokens of all agents, without those read again from a cache.
    pub tokens: u64,
    /// Those read again from a cache. A daemon from before they were counted
    /// apart writes none.
    #[serde(default)]
    pub cached_tokens: u64,
    /// Their cost, in millionths of a dollar.
    pub cost_micros: u64,
}

impl Spent {
    /// The one of the two that was counted later. A count never goes down
    /// within a day, so of one day the higher figures hold.
    fn later(self, other: Self) -> Self {
        match self.day.cmp(&other.day) {
            Ordering::Greater => self,
            Ordering::Less => other,
            Ordering::Equal => Self {
                tokens: self.tokens.max(other.tokens),
                cached_tokens: self.cached_tokens.max(other.cached_tokens),
                cost_micros: self.cost_micros.max(other.cost_micros),
                day: self.day,
            },
        }
    }

    /// Its day, when that is still to come everywhere: the clock was wrong when
    /// it began. It is never dated back by itself. A clock that jumps back and
    /// is then put right would clear the limit.
    #[must_use]
    pub fn day_ahead(&self) -> Option<String> {
        // Somewhere it is already tomorrow.
        let latest = utc_day(days_since_1970() + 1);
        (self.day > latest).then(|| self.day.clone())
    }

    const fn add(&mut self, more: Amount) {
        let mut amount = Amount {
            tokens: self.tokens,
            cached_tokens: self.cached_tokens,
            cost_micros: self.cost_micros,
        };
        amount.add(more);
        self.tokens = amount.tokens;
        self.cached_tokens = amount.cached_tokens;
        self.cost_micros = amount.cost_micros;
    }
}

/// What this service knows.
#[derive(Debug, Default)]
struct Known {
    /// The count it saw last. It holds also when the file is deleted.
    seen: Spent,
    /// What could not be written yet.
    unwritten: Amount,
    /// Whether the user was told that the file can't be read.
    told: bool,
}

impl Known {
    fn all(&self) -> Spent {
        let mut all = self.seen.clone();
        all.add(self.unwritten);
        all
    }
}

/// The count on disk, which the services of all projects add to.
#[derive(Clone, Debug)]
pub struct DaySpend {
    dir: SharedDir,
    known: Arc<Mutex<Known>>,
}

impl DaySpend {
    /// The count in `dir`.
    #[must_use]
    pub fn new(dir: &SharedDir) -> Self {
        Self {
            dir: dir.clone(),
            known: Arc::default(),
        }
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        // Every figure alone is right, so a panic leaves it usable.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was spent, by all services, as far as this one knows. Only to be
    /// shown: [`Self::sure`] is for a limit.
    #[must_use]
    pub fn now(&self) -> Spent {
        let mut known = self.known();
        // Said in the log.
        let _ = self.look(&mut known);
        known.all()
    }

    /// What was spent, by all services.
    ///
    /// # Errors
    /// When the count can't be read, or the others can't hear what was spent
    /// here. Each would then spend up to the limit alone.
    pub fn sure(&self) -> io::Result<Spent> {
        self.keep()?;
        let mut known = self.known();
        self.look(&mut known)?;
        Ok(known.all())
    }

    /// The user asks for something on `day`. The first time on a later day
    /// starts a new count for every service, and answers `true`.
    ///
    /// # Errors
    /// When it can't be read or written, and then the old count goes on.
    pub fn starts(&self, day: &str) -> io::Result<bool> {
        // Most calls end here, without the lock. A clock that went back
        // starts none.
        if self.now().day.as_str() >= day {
            return Ok(false);
        }
        let changing = self.dir.change()?;
        let mut known = self.known();
        self.look(&mut known)?;
        if known.seen.day.as_str() >= day {
            return Ok(false);
        }
        // What was counted before any day was known is of this one.
        let first = known.seen.day.is_empty();
        let mut new = if first { known.all() } else { Spent::default() };
        day.clone_into(&mut new.day);
        self.write(&changing, &new)?;
        known.seen = new;
        known.unwritten = Amount::default();
        Ok(!first)
    }

    /// Adds what an agent spent. What can't be written still counts here,
    /// and is written with the next.
    pub fn add(&self, amount: Amount) {
        // Before the wait for the lock, so a turn that ends meanwhile knows.
        self.known().unwritten.add(amount);
        if let Err(err) = self.keep() {
            say(format_args!("what was spent today is not kept yet: {err}"));
        }
    }

    /// Whether something could not be written yet.
    #[must_use]
    pub fn is_unwritten(&self) -> bool {
        !self.known().unwritten.is_nothing()
    }

    /// Writes what could not be written before.
    ///
    /// # Errors
    /// When it still can't.
    pub fn keep(&self) -> io::Result<()> {
        if !self.is_unwritten() {
            return Ok(());
        }
        let changing = self.dir.change()?;
        let mut known = self.known();
        if known.unwritten.is_nothing() {
            return Ok(());
        }
        self.look(&mut known)?;
        let new = known.all();
        self.write(&changing, &new)?;
        known.seen = new;
        known.unwritten = Amount::default();
        Ok(())
    }

    /// Fails when the file can't be read: others may have spent more than
    /// this service saw.
    fn look(&self, known: &mut Known) -> io::Result<()> {
        match self.read() {
            Ok(spent) => {
                known.seen = mem::take(&mut known.seen).later(spent);
                known.told = false;
                Ok(())
            }
            Err(err) => {
                let err = self.dir.unreadable(SPEND_FILE, &err);
                if !known.told {
                    say(&err);
                }
                known.told = true;
                Err(err)
            }
        }
    }

    fn read(&self) -> io::Result<Spent> {
        let Some(bytes) = self.dir.read(SPEND_FILE)? else {
            return Ok(Spent::default());
        };
        let spent: Spent = serde_json::from_slice(&bytes)?;
        if spent.day.is_empty() || is_day(&spent.day) {
            Ok(spent)
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidData, "it has no date"))
        }
    }

    fn write(&self, changing: &Changing, spent: &Spent) -> io::Result<()> {
        self.dir
            .write(changing, SPEND_FILE, &serde_json::to_vec(spent)?)
    }
}

/// The day it is for the user, as `YYYY-MM-DD`. In UTC when the system
/// doesn't tell.
#[must_use]
pub fn today() -> String {
    let told = computer::program(DATE_PROGRAM).ok();
    let told = told.and_then(|mut date| date.arg(ISO_DAY).output().ok());
    let told = told.filter(|told| told.status.success());
    let day = told.and_then(|told| String::from_utf8(told.stdout).ok());
    day.map(|day| day.trim().to_owned())
        .filter(|day| is_day(day))
        .unwrap_or_else(|| utc_day(days_since_1970()))
}

fn days_since_1970() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_secs() / DAY.as_secs()
}

fn is_day(text: &str) -> bool {
    let digit_or_dash = |(at, byte): (usize, u8)| match at {
        4 | 7 => byte == b'-',
        _ => byte.is_ascii_digit(),
    };
    text.len() == ISO_DAY_LEN && text.bytes().enumerate().all(digit_or_dash)
}

/// The date `days` after 1970-01-01. Years start in March here, so the leap
/// day is the last one of its year.
fn utc_day(days: u64) -> String {
    let days = days + DAYS_BEFORE_1970;
    let (era, day) = (days / ERA_DAYS, days % ERA_DAYS);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!("{:04}-{month:02}-{day:02}", year + era * 400 + next)
}

#[cfg(test)]
#[path = "day_spend_tests.rs"]
mod tests;
