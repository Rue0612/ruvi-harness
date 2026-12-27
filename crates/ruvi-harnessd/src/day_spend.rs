//! What all agents spent together, counted for one day (decision `0074`).
//!
//! The daemon ends when every Ruvi closed, so the count is on disk: closing
//! Ruvi must not clear a limit. It goes back to zero with the first thing
//! the user asks for on a later day. Midnight alone clears nothing, so a
//! team that works at night never gets a second budget.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::computer;
use crate::team_files::write_whole;

/// The file, under the data directory.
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

/// What was spent since the first use of `day`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spent {
    /// `YYYY-MM-DD`, or empty before the first use.
    pub day: String,
    /// Tokens of all agents.
    pub tokens: u64,
    /// Their cost, in millionths of a dollar.
    pub cost_micros: u64,
}

/// The count on disk.
#[derive(Clone, Debug)]
pub struct DaySpend {
    dir: PathBuf,
    saved: Arc<Mutex<Spent>>,
}

impl DaySpend {
    /// The count under `data_dir`. One that can't be read is said, and is
    /// zero.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        let saved = read(&data_dir.join(SPEND_FILE)).unwrap_or_else(|err| {
            eprintln!("ruvi-harnessd: what was spent today is lost and counts from zero: {err}");
            Spent::default()
        });
        Self {
            dir: data_dir.to_path_buf(),
            saved: Arc::new(Mutex::new(saved)),
        }
    }

    /// The count as it was last kept.
    #[must_use]
    pub fn saved(&self) -> Spent {
        let saved = self.saved.lock();
        saved.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The user asks for something on `day`. Whether that starts a new count.
    #[must_use]
    pub fn starts(&self, day: &str) -> bool {
        let mut saved = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        // A clock that went back starts none.
        if saved.day.as_str() >= day {
            return false;
        }
        // What was counted before any day was known is of this one.
        let first = saved.day.is_empty();
        if !first {
            (saved.tokens, saved.cost_micros) = (0, 0);
        }
        day.clone_into(&mut saved.day);
        self.write(&saved);
        !first
    }

    /// Keeps the count that `now` tells. Asked under the lock, so an older
    /// count never comes last.
    pub fn keep(&self, now: impl FnOnce() -> Option<(u64, u64)>) {
        let mut saved = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(now) = now() else { return };
        if (saved.tokens, saved.cost_micros) != now {
            (saved.tokens, saved.cost_micros) = now;
            self.write(&saved);
        }
    }

    fn write(&self, spent: &Spent) {
        let bytes = serde_json::to_vec(spent).map_err(io::Error::from);
        let written = bytes.and_then(|bytes| write_whole(&self.dir, SPEND_FILE, &bytes));
        if let Err(err) = written {
            eprintln!("ruvi-harnessd: what was spent today is not kept: {err}");
        }
    }
}

fn read(path: &Path) -> io::Result<Spent> {
    match fs::read(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Spent::default()),
        bytes => Ok(serde_json::from_slice(&bytes?)?),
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
        .unwrap_or_else(|| {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            utc_day(now.unwrap_or_default().as_secs() / DAY.as_secs())
        })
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
mod tests {
    use super::*;

    fn spent(day: &str, tokens: u64, cost_micros: u64) -> Spent {
        Spent {
            day: day.to_owned(),
            tokens,
            cost_micros,
        }
    }

    #[test]
    fn closing_ruvi_keeps_the_count_and_a_new_day_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let first = DaySpend::new(dir.path());
        first.keep(|| Some((2, 1)));
        assert!(!first.starts("2026-12-27"), "the first day clears nothing");
        first.keep(|| Some((7, 5)));

        let again = DaySpend::new(dir.path());
        assert_eq!(again.saved(), spent("2026-12-27", 7, 5));
        assert!(!again.starts("2026-12-27"));
        assert!(!again.starts("2026-12-26"), "the clock went back");
        assert_eq!(again.saved(), spent("2026-12-27", 7, 5));
        assert!(again.starts("2026-12-28"));
        assert_eq!(DaySpend::new(dir.path()).saved(), spent("2026-12-28", 0, 0));
    }

    #[test]
    fn a_damaged_count_is_zero() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SPEND_FILE), "{").unwrap();
        assert_eq!(DaySpend::new(dir.path()).saved(), Spent::default());
    }

    #[test]
    fn days_are_dates() {
        for (days, date) in [
            (0, "1970-01-01"),
            (59, "1970-03-01"),
            (11_016, "2000-02-29"),
            (20_814, "2026-12-27"),
            (20_818, "2026-12-31"),
            (20_819, "2027-01-01"),
        ] {
            assert_eq!(utc_day(days), date);
        }
        assert!(is_day(&today()));
        assert!(!is_day("27/12/2026") && !is_day(""));
    }
}
