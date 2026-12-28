//! Bounded cache of verified `repo_path -> WorktreeStore` resolutions for
//! RPC handlers on [`crate::supervisor::Supervisor`].
//!
//! Every entry originates from [`WorktreeStore::open`] (which runs
//! `Git::check_config()` and `own::prepare()`). Before returning a cached
//! [`WorktreeStore`], the cache verifies that `<common_dir>` still exists and
//! that the stat fingerprint `(mtime, len, ino, dev, mode)` of
//! `<project_dir>`, `<project_dir>/config`, `<common_dir>/config`, any
//! worktree config file, `<project_dir>/info/exclude`,
//! `<project_dir>/info/attributes`, `<project_dir>/shallow`,
//! `<project_dir>/objects/info/alternates` absence, and any `.git` marker up
//! to the enclosing worktree or repository root still matches. When running in
//! a sandbox, writability protection via `own::check_closed` is also preserved.
//! Any mismatch or missing path evicts the entry and falls back to a fresh
//! [`WorktreeStore::open`].

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::worktrees::{WorktreeStore, ignored::in_a_sandbox, own};

/// Maximum number of canonical repository paths held in [`RepoRootCache`].
const MAX_ENTRIES: usize = 128;
/// Repository Git config file name inside `<project_dir>` and `<common_dir>`.
const CONFIG_FILE: &str = "config";
/// Worktree-specific Git config file name.
const WORKTREE_CONFIG_FILE: &str = "config.worktree";
/// Git marker name at the top of a repository or linked worktree.
const DOT_GIT: &str = ".git";
/// Repository-local ignore rules synced by `own::prepare`.
const EXCLUDE_FILE: &str = "info/exclude";
/// Repository-local attributes synced by `own::prepare`.
const ATTRIBUTES_FILE: &str = "info/attributes";
/// Shallow clone boundary file synced by `own::prepare`.
const SHALLOW_FILE: &str = "shallow";
/// Alternates file whose presence `own::prepare` refuses.
const ALTERNATES_FILE: &str = "objects/info/alternates";

/// Stat fingerprint of one file, directory, or `.git` marker.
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

    /// Stamps a directory without following symlinks.
    fn of_dir(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        meta.is_dir().then(|| Self::from_metadata(&meta))
    }

    /// Stamps a path entry without following symlinks, so replacing a `.git`
    /// file with a symlink or modifying it invalidates the cache.
    fn of_link(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        Some(Self::from_metadata(&meta))
    }
}

/// Stat fingerprint of a path entry and, when it is a symlink, its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PathStamp {
    link: FileStamp,
    target: Option<FileStamp>,
}

impl PathStamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        let target = if meta.file_type().is_symlink() {
            fs::metadata(path)
                .ok()
                .map(|target_meta| FileStamp::from_metadata(&target_meta))
        } else {
            None
        };
        Some(Self {
            link: FileStamp::from_metadata(&meta),
            target,
        })
    }
}

/// Stat stamps of all config files, rule files, directories, and `.git`
/// markers that must stay unchanged for a cached [`WorktreeStore::open`]
/// result to remain valid.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ConfigStamp {
    project_dir: (PathBuf, FileStamp),
    project_config: (PathBuf, FileStamp),
    common_config: (PathBuf, FileStamp),
    alternates: PathBuf,
    extra_configs: Vec<(PathBuf, Option<FileStamp>)>,
    synced_files: Vec<(PathBuf, Option<PathStamp>)>,
    dot_git_markers: Vec<(PathBuf, Option<FileStamp>)>,
    in_sandbox: bool,
}

impl ConfigStamp {
    fn capture(canonical_repo_path: &Path, store: &WorktreeStore) -> Option<Self> {
        let project_dir_path = store.project_dir();
        let project_dir = (
            project_dir_path.to_path_buf(),
            FileStamp::of_dir(project_dir_path)?,
        );
        let project_config_path = project_dir_path.join(CONFIG_FILE);
        let project_config = (
            project_config_path.clone(),
            FileStamp::of_file(&project_config_path)?,
        );
        let common_config_path = store.common_dir().join(CONFIG_FILE);
        let common_config = (
            common_config_path.clone(),
            FileStamp::of_file(&common_config_path)?,
        );
        let alternates = project_dir_path.join(ALTERNATES_FILE);
        if FileStamp::of_link(&alternates).is_some() {
            return None;
        }

        let project_wt_config = project_dir_path.join(WORKTREE_CONFIG_FILE);
        let mut extra_configs = vec![(
            project_wt_config.clone(),
            FileStamp::of_file(&project_wt_config),
        )];
        let synced_files = [EXCLUDE_FILE, ATTRIBUTES_FILE, SHALLOW_FILE]
            .into_iter()
            .map(|rel| {
                let path = project_dir_path.join(rel);
                let stamp = PathStamp::of(&path);
                (path, stamp)
            })
            .collect();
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
            project_dir,
            project_config,
            common_config,
            alternates,
            extra_configs,
            synced_files,
            dot_git_markers,
            in_sandbox: in_a_sandbox(),
        })
    }

    fn matches(&self) -> bool {
        let sandbox = in_a_sandbox();
        sandbox == self.in_sandbox
            && FileStamp::of_dir(&self.project_dir.0) == Some(self.project_dir.1)
            && FileStamp::of_file(&self.project_config.0) == Some(self.project_config.1)
            && FileStamp::of_file(&self.common_config.0) == Some(self.common_config.1)
            && FileStamp::of_link(&self.alternates).is_none()
            && self
                .extra_configs
                .iter()
                .all(|(path, expected)| FileStamp::of_file(path) == *expected)
            && self
                .synced_files
                .iter()
                .all(|(path, expected)| PathStamp::of(path) == *expected)
            && self
                .dot_git_markers
                .iter()
                .all(|(path, expected)| FileStamp::of_link(path) == *expected)
            && (!sandbox || own::check_closed(&self.project_dir.0, true).is_ok())
    }
}

#[derive(Clone, Debug)]
struct CachedRepo {
    store: WorktreeStore,
    stamp: ConfigStamp,
    last_used: u64,
}

#[derive(Debug, Default)]
struct CacheInner {
    entries: HashMap<PathBuf, CachedRepo>,
    clock: u64,
}

/// Bounded cache mapping canonicalized `repo_path` to verified [`WorktreeStore`].
#[derive(Clone, Debug, Default)]
pub(crate) struct RepoRootCache {
    inner: Arc<Mutex<CacheInner>>,
    #[cfg(test)]
    opens: Arc<AtomicU64>,
}

impl RepoRootCache {
    /// Returns the cached [`WorktreeStore`] for `repo_path` when `common_dir`
    /// still exists and all stamped config, rule, and `.git` metadata match.
    pub(crate) fn get(&self, repo_path: &Path) -> Option<WorktreeStore> {
        let key = fs::canonicalize(repo_path).ok()?;
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let valid = inner
            .entries
            .get(&key)
            .is_some_and(|entry| entry.store.common_dir().is_dir() && entry.stamp.matches());
        if !valid {
            inner.entries.remove(&key);
            return None;
        }
        inner.clock = inner.clock.wrapping_add(1);
        let clock = inner.clock;
        let entry = inner.entries.get_mut(&key)?;
        entry.last_used = clock;
        Some(entry.store.clone())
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
                store: store.clone(),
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

    /// Number of times [`crate::supervisor::Supervisor::open_store`] fell
    /// through to [`WorktreeStore::open`].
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

#[cfg(test)]
#[path = "supervisor_repo_cache_tests.rs"]
mod tests;
