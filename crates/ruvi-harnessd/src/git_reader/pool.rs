//! Shared per-repository confined [`GitReader`] pool
//! (`docs/cartography-design.md` §2b).
//!
//! Keeps one open reader per repository so repeated `repo_map` or review
//! reads reuse the persistent `cat-file --batch-command` process without
//! running `git version` in a sandbox on every call. If a reader process fails or
//! times out, the broken reader is dropped so the next read reopens a fresh
//! one.
//!
//! The lock of a repository's reader is taken for one request at a time,
//! never while its files are parsed, so an agent does not wait for the
//! index another agent is building.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::{GitReadError, GitReader};

type ReaderSlot<R> = Arc<Mutex<Option<R>>>;

/// Generic per-repository reader pool, parameterized on `R` so reuse and
/// failure recovery are unit-tested without sandboxes.
pub(crate) struct ReaderPool<R> {
    repos: Arc<Mutex<HashMap<PathBuf, ReaderSlot<R>>>>,
}

impl<R> Clone for ReaderPool<R> {
    fn clone(&self) -> Self {
        Self {
            repos: Arc::clone(&self.repos),
        }
    }
}

impl<R> Default for ReaderPool<R> {
    fn default() -> Self {
        Self {
            repos: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl<R> fmt::Debug for ReaderPool<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReaderPool")
    }
}

impl<R> ReaderPool<R> {
    /// The shared reader of `objects_dir`, which `open` opens when a request
    /// finds none.
    pub(crate) fn reader<O>(&self, objects_dir: &Path, open: O) -> SharedReader<R, O>
    where
        O: Fn() -> Result<R, GitReadError>,
    {
        SharedReader {
            slot: self.repo_slot(objects_dir),
            open,
        }
    }

    fn repo_slot(&self, objects_dir: &Path) -> ReaderSlot<R> {
        let mut repos = self.repos.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            repos
                .entry(objects_dir.to_path_buf())
                .or_insert_with(|| Arc::new(Mutex::new(None))),
        )
    }
}

/// One repository's shared reader, locked for one request at a time.
pub(crate) struct SharedReader<R, O> {
    slot: ReaderSlot<R>,
    open: O,
}

impl<R, O: Fn() -> Result<R, GitReadError>> SharedReader<R, O> {
    /// Runs one git request. When it fails because of the reader itself, the
    /// reader is discarded, so the next request opens a fresh one.
    pub(crate) fn request<T>(
        &self,
        run: impl FnOnce(&mut R) -> Result<T, GitReadError>,
    ) -> Result<T, GitReadError> {
        let mut guard = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        let reader = match guard.as_mut() {
            Some(reader) => reader,
            None => guard.insert((self.open)()?),
        };
        let result = run(reader);
        if let Err(ref err) = result
            && should_reopen(err)
        {
            *guard = None;
        }
        result
    }
}

/// Whether a [`GitReadError`] means the reader process itself failed or timed
/// out and should be reopened on the next read.
#[must_use]
const fn should_reopen(err: &GitReadError) -> bool {
    !matches!(err, GitReadError::NotFound { .. })
}

/// Shared per-repository confined [`GitReader`] pool held by the supervisor.
pub(crate) type SharedGitReaders = ReaderPool<GitReader>;

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{GitReadError, ReaderPool};
    use crate::git_reader::ObjectId;

    #[test]
    fn reuses_reader_and_reopens_after_timeout_or_failure() {
        let pool: ReaderPool<usize> = ReaderPool::default();
        let repo = Path::new("/tmp/repo/.git/objects");
        let opens = AtomicUsize::new(0);
        let open = || Ok::<usize, GitReadError>(opens.fetch_add(1, Ordering::SeqCst) + 1);

        let reader = pool.reader(repo, open);

        assert_eq!(reader.request(|id| Ok(*id)).unwrap(), 1);
        // A second handle on the same repository shares the open reader.
        assert_eq!(pool.reader(repo, open).request(|id| Ok(*id)).unwrap(), 1);
        assert_eq!(opens.load(Ordering::SeqCst), 1);

        // NotFound keeps the healthy reader alive.
        let missing = ObjectId::parse(&"11".repeat(20)).unwrap();
        let _ = reader.request(|_| {
            Err::<(), _>(GitReadError::NotFound {
                id: missing,
                expected: "commit",
            })
        });
        assert_eq!(reader.request(|id| Ok(*id)).unwrap(), 1);

        // Timeout drops the reader so the next request opens a fresh one.
        let err = reader
            .request(|_| {
                Err::<(), _>(GitReadError::Timeout {
                    command: "cat-file",
                })
            })
            .unwrap_err();
        assert!(matches!(err, GitReadError::Timeout { .. }));
        assert_eq!(reader.request(|id| Ok(*id)).unwrap(), 2);
        assert_eq!(opens.load(Ordering::SeqCst), 2);
    }
}
