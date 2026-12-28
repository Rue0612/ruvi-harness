//! The kernel's lock on a file or a directory: one process has it, and it
//! ends with that process, however that ends. It works across sandboxes,
//! where a process number would mean nothing.

use std::fs::{File, TryLockError};
use std::io;
use std::thread;
use std::time::{Duration, Instant};

/// How often one that waits looks again.
const LOOK_EVERY: Duration = Duration::from_millis(20);

/// Why there is no lock.
#[derive(Debug, thiserror::Error)]
pub enum FileLockError {
    /// Somebody has it.
    #[error("it is in use")]
    Taken,
    /// It can't be locked, so nobody knows whether somebody has it.
    #[error("it cannot be locked: {0}")]
    Io(#[from] io::Error),
}

/// The only lock on a file or a directory, until it is dropped.
#[derive(Debug)]
pub struct FileLock(File);

impl FileLock {
    /// Locks `file` if nobody has it now, not even this process through
    /// another [`File`].
    ///
    /// # Errors
    /// Somebody has it, or it can't be locked.
    pub fn take(file: File) -> Result<Self, FileLockError> {
        Self::wait(file, Duration::ZERO)
    }

    /// Like [`Self::take`], but waits for who has it, `longest` at most: that
    /// process may be stopped and never let go.
    ///
    /// # Errors
    /// Somebody still has it, or it can't be locked.
    pub fn wait(file: File, longest: Duration) -> Result<Self, FileLockError> {
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self(file)),
                Err(TryLockError::Error(err)) => return Err(err.into()),
                Err(TryLockError::WouldBlock) if start.elapsed() >= longest => {
                    return Err(FileLockError::Taken);
                }
                Err(TryLockError::WouldBlock) => thread::sleep(LOOK_EVERY),
            }
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // Closing isn't enough: a program that starts at this moment has the
        // file too, until it runs.
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(60);
    const LONG: Duration = Duration::from_secs(20);

    fn is_taken(lock: &Result<FileLock, FileLockError>) -> bool {
        matches!(lock, Err(FileLockError::Taken))
    }

    #[test]
    fn a_file_or_a_directory_has_one_lock_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("file");
        std::fs::write(&file, "").unwrap();
        for path in [tmp.path(), &file] {
            let open = || File::open(path).unwrap();
            let lock = FileLock::take(open()).unwrap();
            assert!(is_taken(&FileLock::take(open())));
            drop(lock);
            FileLock::take(open()).unwrap();
        }
    }

    #[test]
    fn a_wait_ends_with_the_lock_or_with_its_time() {
        let tmp = tempfile::tempdir().unwrap();
        let open = || File::open(tmp.path()).unwrap();
        let lock = FileLock::take(open()).unwrap();
        let start = Instant::now();
        assert!(is_taken(&FileLock::wait(open(), SHORT)));
        assert!(start.elapsed() >= SHORT);

        let other = open();
        let waits = thread::spawn(move || FileLock::wait(other, LONG).map(drop));
        thread::sleep(SHORT);
        drop(lock);
        waits.join().unwrap().unwrap();
    }

    /// As a program does that starts while the lock is held.
    #[test]
    fn a_copy_of_the_file_does_not_keep_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let file = File::open(tmp.path()).unwrap();
        let _copy = file.try_clone().unwrap();
        drop(FileLock::take(file).unwrap());
        FileLock::take(File::open(tmp.path()).unwrap()).unwrap();
    }
}
