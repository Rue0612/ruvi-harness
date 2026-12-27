//! One daemon for each data directory (decision `0074`).
//!
//! The daemon holds the kernel's lock on one file for as long as it runs. A
//! crash gives it back too, and no other program can hold it by accident.
//! The file itself stays and says nothing.

use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use collective::private_fs::private_options;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;

/// The file, under the data directory.
const LOCK_FILE: &str = "daemon.lock";
/// How long a new daemon waits for one that leaves, or that starts too and
/// doesn't answer yet.
const LONGEST_WAIT: Duration = Duration::from_secs(10);
const LOOK_EVERY: Duration = Duration::from_millis(20);

/// Why this daemon can't have the data.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    /// Another daemon has it.
    #[error("another ruvi-harnessd already runs with this data")]
    Taken,
    /// The file can't be used, so nobody knows.
    #[error("cannot lock the data directory: {0}")]
    Io(#[from] io::Error),
}

/// The right to use a data directory, until it is dropped.
#[derive(Debug)]
pub struct DaemonLock {
    _file: File,
}

impl DaemonLock {
    /// Takes `data_dir`. While another daemon has it, waits for its end,
    /// unless it `answers`.
    ///
    /// # Errors
    /// Another daemon keeps it, or the lock can't be used.
    pub fn take(data_dir: &Path, answers: impl Fn() -> bool) -> Result<Self, LockError> {
        ensure_private_dir(data_dir)?;
        let mut options = private_options();
        let options = options.create(true).write(true).truncate(false);
        let file = options.open(data_dir.join(LOCK_FILE))?;
        let start = Instant::now();
        while !try_lock(&file)? {
            if answers() || start.elapsed() >= LONGEST_WAIT {
                return Err(LockError::Taken);
            }
            thread::sleep(LOOK_EVERY);
        }
        Ok(Self { _file: file })
    }

    /// Whether no daemon has `data_dir`. Makes nothing.
    ///
    /// # Errors
    /// When that can't be known.
    pub fn is_free(data_dir: &Path) -> io::Result<bool> {
        match File::open(data_dir.join(LOCK_FILE)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(true),
            file => match file?.try_lock_shared() {
                Ok(()) => Ok(true),
                Err(TryLockError::WouldBlock) => Ok(false),
                Err(TryLockError::Error(err)) => Err(err),
            },
        }
    }
}

fn try_lock(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_has_the_data_until_it_lets_go() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("data");
        assert!(DaemonLock::is_free(&dir).unwrap());
        assert!(!dir.exists(), "looking makes nothing");
        let lock = DaemonLock::take(&dir, || true).unwrap();
        assert!(!DaemonLock::is_free(&dir).unwrap());
        let second = DaemonLock::take(&dir, || true);
        assert!(matches!(second, Err(LockError::Taken)));

        let waits = thread::spawn(move || DaemonLock::take(&dir, || false).map(drop));
        thread::sleep(LOOK_EVERY * 3);
        drop(lock);
        waits.join().unwrap().unwrap();
    }

    /// Without a lock nobody knows, so no daemon starts.
    #[test]
    fn a_lock_that_cannot_be_used_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join(LOCK_FILE)).unwrap();
        let taken = DaemonLock::take(tmp.path(), || false);
        assert!(matches!(taken, Err(LockError::Io(_))));
    }
}
