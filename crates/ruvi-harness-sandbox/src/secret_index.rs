//! Per-worktree Linux `inotify`-backed index of `.env` and `.envrc` secret files.
//!
//! Avoids re-walking the entire worktree on every Zone A and Zone C sandbox
//! launch. Watches are registered on every visited directory (except `.git`)
//! before listing it so concurrent creations cannot slip between listing and
//! watching. Any queue overflow, watch limit exhaustion (`ENOSPC`), or
//! unexpected watch error discards stale state and fails closed by falling back
//! to a full [`crate::env_guards::secret_env_files`] walk.

use std::path::{Path, PathBuf};

use crate::env_guards::secret_env_files;
use crate::zone_specs::SandboxError;

#[cfg(target_os = "linux")]
#[path = "secret_index_linux.rs"]
mod linux_impl;

#[cfg(target_os = "linux")]
use linux_impl::State;

/// Per-worktree cache of secret `.env` / `.envrc` paths, updated incrementally
/// from non-blocking Linux `inotify` events on each sandbox launch.
///
/// Dropping this value closes its `inotify` file descriptor and releases all
/// kernel watches for the worktree.
#[derive(Debug)]
pub struct WorktreeSecretIndex {
    worktree: PathBuf,
    #[cfg(target_os = "linux")]
    state: std::sync::Mutex<State>,
}

impl WorktreeSecretIndex {
    /// Creates a lazy index for `worktree`. No filesystem walk or watch
    /// registration happens until the first sandbox launch queries it.
    #[must_use]
    pub fn new(worktree: PathBuf) -> Self {
        Self {
            worktree,
            #[cfg(target_os = "linux")]
            state: std::sync::Mutex::new(State::default()),
        }
    }

    /// The worktree root this index covers.
    #[must_use]
    pub fn worktree(&self) -> &Path {
        &self.worktree
    }

    /// Returns every secret file below `worktree` and whether it is a directory.
    ///
    /// On Linux, initializes the index with one full walk and `inotify` watches,
    /// then drains pending events on subsequent calls. Falls back to a full walk
    /// if `worktree` does not match this index or if `inotify` cannot keep up.
    pub(crate) fn secret_env_files(
        &self,
        worktree: &Path,
    ) -> Result<Vec<(PathBuf, bool)>, SandboxError> {
        if worktree != self.worktree {
            return secret_env_files(worktree);
        }
        #[cfg(target_os = "linux")]
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.secret_env_files(&self.worktree)
        }
        #[cfg(not(target_os = "linux"))]
        {
            secret_env_files(worktree)
        }
    }

    /// Number of full-worktree scans performed by this index.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn full_scan_count(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .full_scans
    }

    /// Number of incremental event-drain passes performed by this index.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn incremental_drain_count(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .incremental_drains
    }

    /// Whether the index currently holds an active `inotify` instance.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn is_watching(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .is_some()
    }

    /// Simulates a kernel `IN_Q_OVERFLOW` event on the next drain.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn inject_overflow_for_test(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .force_overflow_once = true;
    }

    /// Simulates `ENOSPC` watch-registration failure on subsequent `add_watch` calls.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn fail_watch_with_enospc_for_test(&self, fail: bool) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .force_enospc = fail;
    }
}

#[cfg(test)]
#[path = "secret_index_tests.rs"]
mod tests;
