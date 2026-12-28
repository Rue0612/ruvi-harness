//! One daemon for each data directory (decision `0074`).
//!
//! The daemon holds the kernel's lock on the directory itself for as long as
//! it runs. A crash gives it back too. No file in it would do: the plugin can
//! delete every one, and a deleted lock would hide a daemon that runs.

use std::fs::File;
use std::io;
use std::path::Path;
use std::time::Duration;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use crate::file_lock::{FileLock, FileLockError};

/// How long a new daemon waits for one that leaves.
const LONGEST_WAIT: Duration = Duration::from_secs(10);

/// Why this daemon can't have the data.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    /// Another daemon has it.
    #[error("another ruvi-harnessd already runs with this data")]
    Taken,
    /// The directory can't be locked, so nobody knows.
    #[error("cannot lock the data directory: {0}")]
    Io(#[from] io::Error),
}

/// The right to use a data directory, until it is dropped.
#[derive(Debug)]
pub struct DaemonLock {
    _dir: FileLock,
}

impl DaemonLock {
    /// Takes `data_dir`. While another daemon has it, waits for its end.
    ///
    /// # Errors
    /// Another daemon keeps it, or the lock can't be used.
    pub fn take(data_dir: &Path) -> Result<Self, LockError> {
        ensure_private_dir(data_dir)?;
        match FileLock::wait(File::open(data_dir)?, LONGEST_WAIT) {
            Ok(dir) => Ok(Self { _dir: dir }),
            Err(FileLockError::Io(err)) => Err(err.into()),
            Err(FileLockError::Taken) => Err(LockError::Taken),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const A_MOMENT: Duration = Duration::from_millis(60);

    #[test]
    fn the_next_one_waits_until_the_first_lets_go() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("data");
        let lock = DaemonLock::take(&dir).unwrap();
        let waits = thread::spawn(move || DaemonLock::take(&dir).map(drop));
        thread::sleep(A_MOMENT);
        assert!(!waits.is_finished());
        drop(lock);
        waits.join().unwrap().unwrap();
    }

    /// Whoever can write in the directory can't take the lock away.
    #[test]
    fn the_lock_outlives_every_file_of_the_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let _lock = DaemonLock::take(tmp.path()).unwrap();
        for entry in std::fs::read_dir(tmp.path()).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        assert!(FileLock::take(File::open(tmp.path()).unwrap()).is_err());
    }

    /// Without a lock nobody knows, so no daemon starts.
    #[test]
    fn a_lock_that_cannot_be_used_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("data");
        std::fs::write(&file, "").unwrap();
        assert!(matches!(DaemonLock::take(&file), Err(LockError::Io(_))));
    }
}
