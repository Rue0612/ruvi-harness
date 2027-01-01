//! Bounded cache of verified `repo_path -> repo_root` resolutions for
//! `chat/*` RPCs on [`crate::supervisor::Supervisor`].
//!
//! Every entry originates from [`WorktreeStore::open`] (which runs
//! `Git::check_config()`). Before returning a cached `repo_root`, the cache
//! verifies that `<common_dir>` still exists and that the stat fingerprint
//! `(mtime, len, ino, dev, mode)` of `<common_dir>/config`, any worktree
//! config file, and any `.git` marker up to the enclosing worktree or
//! repository root still matches. Any mismatch or missing path evicts the
//! entry and falls back to a fresh [`WorktreeStore::open`].

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::worktrees::WorktreeStore;

/// Maximum number of canonical repository paths held in [`RepoRootCache`].
const MAX_ENTRIES: usize = 128;
/// Repository Git config file name inside `<common_dir>`.
const CONFIG_FILE: &str = "config";
/// Worktree-specific Git config file name.
const WORKTREE_CONFIG_FILE: &str = "config.worktree";
/// Git marker name at the top of a repository or linked worktree.
const DOT_GIT: &str = ".git";

/// Stat fingerprint of one file or `.git` marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    mtime: i64,
    mtime_nsec: i64,
    len: u64,
    ino: u64,
    dev: u64,
    mode: u32,
}

impl FileStamp {
    fn from_metadata(meta: &fs::Metadata) -> Self {
        Self {
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            len: meta.len(),
            ino: meta.ino(),
            dev: meta.dev(),
            mode: meta.mode(),
        }
    }

    /// Stamps a regular file (following symlinks via `fs::metadata`).
    fn of_file(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        meta.is_file().then(|| Self::from_metadata(&meta))
    }

    /// Stamps a `.git` entry without following symlinks, so replacing a `.git`
    /// file with a symlink or modifying it invalidates the cache.
    fn of_link(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        Some(Self::from_metadata(&meta))
    }
}

/// Stat stamps of all config files and `.git` markers that must stay unchanged
/// for a cached [`WorktreeStore::open`] result to remain valid.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ConfigStamp {
    common_config: (PathBuf, FileStamp),
    extra_configs: Vec<(PathBuf, Option<FileStamp>)>,
    dot_git_markers: Vec<(PathBuf, Option<FileStamp>)>,
}

impl ConfigStamp {
    fn capture(canonical_repo_path: &Path, store: &WorktreeStore) -> Option<Self> {
        let common_dir = store.project_dir();
        let common_config_path = common_dir.join(CONFIG_FILE);
        let common_config = (
            common_config_path.clone(),
            FileStamp::of_file(&common_config_path)?,
        );

        let common_wt_config = common_dir.join(WORKTREE_CONFIG_FILE);
        let mut extra_configs = vec![(
            common_wt_config.clone(),
            FileStamp::of_file(&common_wt_config),
        )];
        let mut dot_git_markers = Vec::new();
        let mut found_boundary = false;

        for ancestor in canonical_repo_path.ancestors() {
            let marker = ancestor.join(DOT_GIT);
            let stamp = FileStamp::of_link(&marker);
            let present = stamp.is_some();
            dot_git_markers.push((marker, stamp));
            if present {
                found_boundary = true;
                if ancestor != store.repo_root() {
                    // Resolve the linked worktree's gitdir from the repository's
                    // own records, never by trusting the worktree `.git` file.
                    let wt_git_dir = store.user_record_of(ancestor)?;
                    let wt_config = wt_git_dir.join(WORKTREE_CONFIG_FILE);
                    extra_configs.push((wt_config.clone(), FileStamp::of_file(&wt_config)));
                }
                break;
            }
        }

        if !found_boundary {
            return None;
        }

        Some(Self {
            common_config,
            extra_configs,
            dot_git_markers,
        })
    }

    fn matches(&self) -> bool {
        FileStamp::of_file(&self.common_config.0) == Some(self.common_config.1)
            && self
                .extra_configs
                .iter()
                .all(|(path, expected)| FileStamp::of_file(path) == *expected)
            && self
                .dot_git_markers
                .iter()
                .all(|(path, expected)| FileStamp::of_link(path) == *expected)
    }
}

#[derive(Clone, Debug)]
struct CachedRepo {
    repo_root: PathBuf,
    common_dir: PathBuf,
    stamp: ConfigStamp,
    last_used: u64,
}

#[derive(Debug, Default)]
struct CacheInner {
    entries: HashMap<PathBuf, CachedRepo>,
    clock: u64,
}

/// Bounded cache mapping canonicalized `repo_path` to verified `repo_root`.
#[derive(Clone, Debug, Default)]
pub(crate) struct RepoRootCache {
    inner: Arc<Mutex<CacheInner>>,
    #[cfg(test)]
    opens: Arc<AtomicU64>,
}

impl RepoRootCache {
    /// Returns the cached `repo_root` for `repo_path` when `common_dir` still
    /// exists and all stamped config and `.git` metadata match.
    pub(crate) fn get(&self, repo_path: &Path) -> Option<PathBuf> {
        self.get_with_project_dir(repo_path).map(|(root, _)| root)
    }

    /// Returns the cached `(repo_root, project_dir)` for `repo_path` when
    /// `common_dir` still exists and all stamped config and `.git` metadata
    /// match.
    pub(crate) fn get_with_project_dir(&self, repo_path: &Path) -> Option<(PathBuf, PathBuf)> {
        let key = fs::canonicalize(repo_path).ok()?;
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let valid = inner
            .entries
            .get(&key)
            .is_some_and(|entry| entry.common_dir.is_dir() && entry.stamp.matches());
        if !valid {
            inner.entries.remove(&key);
            return None;
        }
        inner.clock = inner.clock.wrapping_add(1);
        let clock = inner.clock;
        let entry = inner.entries.get_mut(&key)?;
        entry.last_used = clock;
        Some((entry.repo_root.clone(), entry.common_dir.clone()))
    }

    /// Inserts or refreshes a verified [`WorktreeStore`] resolution for
    /// `repo_path`, evicting the least-recently-used entry when full.
    pub(crate) fn insert(&self, repo_path: &Path, store: &WorktreeStore) {
        let Ok(key) = fs::canonicalize(repo_path) else {
            return;
        };
        let Some(stamp) = ConfigStamp::capture(&key, store) else {
            return;
        };
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if !inner.entries.contains_key(&key)
            && inner.entries.len() >= MAX_ENTRIES
            && let Some(oldest) = inner
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(path, _)| path.clone())
        {
            inner.entries.remove(&oldest);
        }
        inner.clock = inner.clock.wrapping_add(1);
        let last_used = inner.clock;
        inner.entries.insert(
            key,
            CachedRepo {
                repo_root: store.repo_root().to_path_buf(),
                common_dir: store.project_dir().to_path_buf(),
                stamp,
                last_used,
            },
        );
    }

    /// Evicts any cached entry for `repo_path`.
    pub(crate) fn evict(&self, repo_path: &Path) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.entries.remove(repo_path);
        if let Ok(canonical) = fs::canonicalize(repo_path) {
            inner.entries.remove(&canonical);
        }
    }

    /// Records a cache miss that invoked [`WorktreeStore::open`].
    #[cfg(test)]
    pub(crate) fn record_open(&self) {
        self.opens.fetch_add(1, Ordering::Relaxed);
    }

    /// Number of times `chat_root` fell through to [`WorktreeStore::open`].
    #[cfg(test)]
    pub(crate) fn open_count(&self) -> u64 {
        self.opens.load(Ordering::Relaxed)
    }

    /// Number of entries currently cached.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .len()
    }
}
