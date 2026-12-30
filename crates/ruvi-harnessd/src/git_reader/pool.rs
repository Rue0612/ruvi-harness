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

use super::{BlobRead, GitReadError, GitReader, ObjectId, ObjectReader, TreeDiff, TreeListing};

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

impl<R, O> ObjectReader for SharedReader<R, O>
where
    R: ObjectReader,
    O: Fn() -> Result<R, GitReadError>,
{
    fn tree_of(&mut self, commit: ObjectId) -> Result<ObjectId, GitReadError> {
        self.request(|reader| reader.tree_of(commit))
    }

    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        self.request(|reader| reader.read_blob(blob))
    }

    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        self.request(|reader| reader.list_tree(tree))
    }

    fn changed_files(&mut self, old: ObjectId, new: ObjectId) -> Result<TreeDiff, GitReadError> {
        self.request(|reader| reader.changed_files(old, new))
    }

    fn history(&mut self, commit: ObjectId) -> Result<Vec<TreeDiff>, GitReadError> {
        self.request(|reader| reader.history(commit))
    }

    fn history_since(
        &mut self,
        start: ObjectId,
        tip: ObjectId,
    ) -> Result<Vec<TreeDiff>, GitReadError> {
        self.request(|reader| reader.history_since(start, tip))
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
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::{GitReadError, ReaderPool};
    use crate::git_reader::{
        BlobRead, ObjectId, ObjectReader, Skipped, TreeChange, TreeDiff, TreeFile, TreeListing,
    };
    use crate::review::{BlobSource, build_plan};

    fn oid(n: u8) -> ObjectId {
        ObjectId::parse(&format!("{n:02x}").repeat(20)).unwrap()
    }

    struct FakeReader {
        id: usize,
        tree: ObjectId,
        blob: ObjectId,
        fail_next: Arc<AtomicBool>,
    }

    impl FakeReader {
        fn maybe_fail(&self, command: &'static str) -> Result<(), GitReadError> {
            if self.fail_next.swap(false, Ordering::SeqCst) {
                return Err(GitReadError::Timeout { command });
            }
            Ok(())
        }
    }

    impl ObjectReader for FakeReader {
        fn tree_of(&mut self, commit: ObjectId) -> Result<ObjectId, GitReadError> {
            self.maybe_fail("cat-file")?;
            if commit == oid(99) {
                return Err(GitReadError::NotFound {
                    id: commit,
                    expected: "commit",
                });
            }
            Ok(self.tree)
        }

        fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
            self.maybe_fail("cat-file")?;
            if blob == self.blob {
                Ok(BlobRead::Bytes(
                    format!("reader-{}\n", self.id).into_bytes(),
                ))
            } else {
                Err(GitReadError::NotFound {
                    id: blob,
                    expected: "blob",
                })
            }
        }

        fn list_tree(&mut self, _tree: ObjectId) -> Result<TreeListing, GitReadError> {
            self.maybe_fail("ls-tree")?;
            Ok(TreeListing {
                files: vec![TreeFile {
                    path: "src/lib.rs".to_owned(),
                    blob: self.blob,
                    executable: false,
                }],
                skipped: Skipped::default(),
            })
        }

        fn changed_files(
            &mut self,
            _old: ObjectId,
            _new: ObjectId,
        ) -> Result<TreeDiff, GitReadError> {
            self.maybe_fail("diff-tree")?;
            Ok(TreeDiff {
                changes: vec![TreeChange {
                    path: "src/lib.rs".to_owned(),
                    old: None,
                    new: Some(self.blob),
                    replaced: false,
                }],
                skipped: Skipped::default(),
            })
        }

        fn history(&mut self, _commit: ObjectId) -> Result<Vec<TreeDiff>, GitReadError> {
            self.maybe_fail("rev-list")?;
            Ok(vec![TreeDiff {
                changes: vec![TreeChange {
                    path: "src/lib.rs".to_owned(),
                    old: None,
                    new: Some(self.blob),
                    replaced: false,
                }],
                skipped: Skipped::default(),
            }])
        }

        fn history_since(
            &mut self,
            _start: ObjectId,
            tip: ObjectId,
        ) -> Result<Vec<TreeDiff>, GitReadError> {
            self.history(tip)
        }
    }

    impl BlobSource for FakeReader {
        fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
            ObjectReader::read_blob(self, blob)
        }
    }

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

    #[test]
    fn object_reader_and_blob_source_reuse_and_reopen_on_failure() {
        let pool: ReaderPool<FakeReader> = ReaderPool::default();
        let repo = Path::new("/tmp/repo/.git/objects");
        let opens = Arc::new(AtomicUsize::new(0));
        let fail_next = Arc::new(AtomicBool::new(false));
        let (commit, tree, blob) = (oid(1), oid(2), oid(3));
        let open = || {
            let id = opens.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(FakeReader {
                id,
                tree,
                blob,
                fail_next: Arc::clone(&fail_next),
            })
        };

        let mut reader = pool.reader(repo, open);
        assert_eq!(ObjectReader::tree_of(&mut reader, commit).unwrap(), tree);
        let diff = ObjectReader::changed_files(&mut reader, tree, tree).unwrap();
        let plan = build_plan(&mut reader, diff).unwrap();
        assert_eq!(plan.changes.len(), 1);
        assert_eq!(
            ObjectReader::list_tree(&mut reader, tree)
                .unwrap()
                .files
                .len(),
            1
        );
        assert_eq!(ObjectReader::history(&mut reader, commit).unwrap().len(), 1);
        assert_eq!(
            ObjectReader::history_since(&mut reader, commit, commit)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(opens.load(Ordering::SeqCst), 1);

        // NotFound keeps the warm reader alive.
        assert!(matches!(
            ObjectReader::tree_of(&mut reader, oid(99)),
            Err(GitReadError::NotFound { .. })
        ));
        assert_eq!(
            BlobSource::read_blob(&mut reader, blob).unwrap(),
            BlobRead::Bytes(b"reader-1\n".to_vec())
        );
        assert_eq!(opens.load(Ordering::SeqCst), 1);

        // Process failure drops the reader so the next call opens a fresh one.
        fail_next.store(true, Ordering::SeqCst);
        assert!(matches!(
            ObjectReader::read_blob(&mut reader, blob),
            Err(GitReadError::Timeout { .. })
        ));
        assert_eq!(
            BlobSource::read_blob(&mut reader, blob).unwrap(),
            BlobRead::Bytes(b"reader-2\n".to_vec())
        );
        assert_eq!(opens.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn sequential_and_nested_compound_flows_open_once() {
        const REPEATS: usize = 4;
        const OPEN_COST: Duration = Duration::from_millis(2);
        let repo = Path::new("/tmp/repo/.git/objects");
        let (commit, tree, blob) = (oid(10), oid(11), oid(12));
        let fail_next = Arc::new(AtomicBool::new(false));

        let open_with_cost = |counter: &Arc<AtomicUsize>| -> Result<FakeReader, GitReadError> {
            std::thread::sleep(OPEN_COST);
            let id = counter.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(FakeReader {
                id,
                tree,
                blob,
                fail_next: Arc::clone(&fail_next),
            })
        };

        // Baseline unpooled: N opens for review_prepare + 3N opens for test_together.
        let unpooled_opens = Arc::new(AtomicUsize::new(0));
        let unpooled_start = Instant::now();
        for _ in 0..REPEATS {
            let mut r = open_with_cost(&unpooled_opens).unwrap();
            let diff = ObjectReader::changed_files(&mut r, tree, tree).unwrap();
            let _ = build_plan(&mut r, diff).unwrap();
            // Compound test_together -> join_works -> run_test_at (3 readers).
            let mut outer = open_with_cost(&unpooled_opens).unwrap();
            let _ = ObjectReader::list_tree(&mut outer, tree).unwrap();
            let mut joiner = open_with_cost(&unpooled_opens).unwrap();
            let _ = ObjectReader::read_blob(&mut joiner, blob).unwrap();
            let mut runner = open_with_cost(&unpooled_opens).unwrap();
            let _ = ObjectReader::list_tree(&mut runner, tree).unwrap();
        }
        let unpooled_elapsed = unpooled_start.elapsed();
        assert_eq!(unpooled_opens.load(Ordering::SeqCst), REPEATS * 4);

        // Pooled: one open across all sequential and nested compound flows.
        let pool: ReaderPool<FakeReader> = ReaderPool::default();
        let pooled_opens = Arc::new(AtomicUsize::new(0));
        let pooled_start = Instant::now();
        for _ in 0..REPEATS {
            let mut r = pool.reader(repo, || open_with_cost(&pooled_opens));
            let t = ObjectReader::tree_of(&mut r, commit).unwrap();
            let diff = ObjectReader::changed_files(&mut r, t, t).unwrap();
            let _ = build_plan(&mut r, diff).unwrap();

            // Nested handles on the same repository must reuse without deadlock.
            let mut outer = pool.reader(repo, || open_with_cost(&pooled_opens));
            let _ = ObjectReader::list_tree(&mut outer, t).unwrap();
            {
                let mut joiner = pool.reader(repo, || open_with_cost(&pooled_opens));
                let _ = ObjectReader::read_blob(&mut joiner, blob).unwrap();
            }
            {
                let mut runner = pool.reader(repo, || open_with_cost(&pooled_opens));
                let _ = ObjectReader::list_tree(&mut runner, t).unwrap();
            }
            let _ = ObjectReader::tree_of(&mut outer, commit).unwrap();
        }
        let pooled_elapsed = pooled_start.elapsed();
        assert_eq!(pooled_opens.load(Ordering::SeqCst), 1);
        assert!(
            pooled_elapsed < unpooled_elapsed,
            "pooled ({pooled_elapsed:?}) should be faster than unpooled ({unpooled_elapsed:?})"
        );
    }

    #[test]
    fn no_production_handler_bypasses_shared_git_readers() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![src_dir.clone()];
        let mut violations = HashMap::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                    continue;
                }
                let rel = path
                    .strip_prefix(&src_dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if rel.ends_with("_tests.rs") || rel == "git_reader/pool.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for (idx, line) in text.lines().enumerate() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("//") {
                        continue;
                    }
                    if line.contains(".object_reader(") || line.contains("fn object_reader(") {
                        violations.insert(format!("{rel}:{}", idx + 1), trimmed.to_owned());
                    }
                    if line.contains("GitReader::open(") && rel != "supervisor_review.rs" {
                        violations.insert(format!("{rel}:{}", idx + 1), trimmed.to_owned());
                    }
                }
            }
        }
        assert!(
            violations.is_empty(),
            "found handlers bypassing SharedGitReaders: {violations:#?}"
        );
    }
}
