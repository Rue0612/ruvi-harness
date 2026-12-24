//! Shared per-repository confined [`GitReader`] pool
//! (`docs/cartography-design.md` §2b).
//!
//! Keeps one open reader per repository so repeated `repo_map` or review
//! reads reuse the persistent `cat-file --batch-command` process without
//! spawning `bwrap git version` on every call. If a reader process fails or
//! times out, the broken reader is dropped so the next read reopens a fresh
//! one.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::{GitReadError, GitReader};

type ReaderSlot<R> = Arc<Mutex<Option<R>>>;

/// Generic per-repository reader pool, parameterized on `R` so reuse and
/// failure recovery are unit-tested without `bwrap`.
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
    /// Runs `f` with the shared reader for `objects_dir`, opening one via
    /// `open` when absent. When `f` returns an error for which `should_drop`
    /// is true, the cached reader is discarded so the next call reopens a
    /// fresh one.
    pub(crate) fn with_reader<T, E>(
        &self,
        objects_dir: &Path,
        open: impl FnOnce() -> Result<R, E>,
        should_drop: impl Fn(&E) -> bool,
        f: impl FnOnce(&mut R) -> Result<T, E>,
    ) -> Result<T, E> {
        let slot = self.repo_slot(objects_dir);
        let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
        let reader = match guard.as_mut() {
            Some(reader) => reader,
            None => guard.insert(open()?),
        };
        let result = f(reader);
        if let Err(ref err) = result
            && should_drop(err)
        {
            *guard = None;
        }
        result
    }

    fn repo_slot(&self, objects_dir: &Path) -> Arc<Mutex<Option<R>>> {
        let mut repos = self.repos.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            repos
                .entry(objects_dir.to_path_buf())
                .or_insert_with(|| Arc::new(Mutex::new(None))),
        )
    }
}

/// Whether a [`GitReadError`] means the reader process itself failed or timed
/// out and should be reopened on the next read.
#[must_use]
pub(crate) const fn should_reopen(err: &GitReadError) -> bool {
    !matches!(err, GitReadError::NotFound { .. })
}

/// Shared per-repository confined [`GitReader`] pool held by the supervisor.
pub(crate) type SharedGitReaders = ReaderPool<GitReader>;

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{GitReadError, ReaderPool, should_reopen};
    use crate::git_reader::ObjectId;

    #[test]
    fn reuses_reader_and_reopens_after_timeout_or_failure() {
        let pool: ReaderPool<usize> = ReaderPool::default();
        let repo = Path::new("/tmp/repo/.git/objects");
        let opens = AtomicUsize::new(0);
        let open = || Ok::<usize, GitReadError>(opens.fetch_add(1, Ordering::SeqCst) + 1);

        let first = pool
            .with_reader(repo, open, should_reopen, |id| Ok(*id))
            .unwrap();
        let second = pool
            .with_reader(repo, open, should_reopen, |id| Ok(*id))
            .unwrap();
        assert_eq!(first, 1);
        assert_eq!(second, 1);
        assert_eq!(opens.load(Ordering::SeqCst), 1);

        // NotFound keeps the healthy reader alive.
        let missing = ObjectId::parse(&"11".repeat(20)).unwrap();
        let _ = pool.with_reader(repo, open, should_reopen, |_| {
            Err::<(), _>(GitReadError::NotFound {
                id: missing,
                expected: "commit",
            })
        });
        let still_first = pool
            .with_reader(repo, open, should_reopen, |id| Ok(*id))
            .unwrap();
        assert_eq!(still_first, 1);

        // Timeout drops the reader so the next call reopens a fresh one.
        let err = pool
            .with_reader(repo, open, should_reopen, |_| {
                Err::<(), _>(GitReadError::Timeout {
                    command: "cat-file",
                })
            })
            .unwrap_err();
        assert!(matches!(err, GitReadError::Timeout { .. }));

        let reopened = pool
            .with_reader(repo, open, should_reopen, |id| Ok(*id))
            .unwrap();
        assert_eq!(reopened, 2);
        assert_eq!(opens.load(Ordering::SeqCst), 2);
    }
}
