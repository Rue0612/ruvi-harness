//! How much of the disk the agents' files take, in all projects.
//!
//! No service sees the files of another project (decision `0081`), so each
//! measures its own and tells the others in `<shared dir>/disk/<key>`.

use std::fmt;
use std::io;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};

pub use crate::disk_scan::{DiskBreakdown, bytes_in, scan_workspace_dirs};
use crate::shared::{SharedDir, names_in};
use crate::worktrees::project_key;

/// Directory under the shared one, with a file for each service.
const DISK_DIR: &str = "disk";
/// How a file ends, so one that is being written is told apart.
const FILE_SUFFIX: &str = ".bytes";

/// Result of a coalesced disk measurement, tagged with the scan generation
/// that produced it.
#[derive(Clone, Debug)]
pub struct MeasuredDisk {
    /// Monotonic generation of the scan that produced `breakdown`.
    pub generation: u64,
    /// Single-pass total and per-worktree breakdown.
    pub breakdown: Arc<DiskBreakdown>,
}

/// What each service told about its use.
#[derive(Clone, Debug)]
pub struct DiskUse {
    shared: SharedDir,
    /// The file of this service.
    own: String,
    scans: Arc<SingleFlight>,
}

struct SingleFlight {
    state: Mutex<ScanState>,
    done: Condvar,
    /// Serializes writes to `<shared>/disk/<own>` without blocking scans.
    tell_lock: Mutex<()>,
    #[cfg(test)]
    leader_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl fmt::Debug for SingleFlight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SingleFlight").finish_non_exhaustive()
    }
}

impl Default for SingleFlight {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            done: Condvar::new(),
            tell_lock: Mutex::default(),
            #[cfg(test)]
            leader_hook: Mutex::default(),
        }
    }
}

#[derive(Debug, Default)]
struct ScanState {
    /// Incremented every time a leader starts a filesystem scan.
    generation: u64,
    /// `true` while a leader thread is actively scanning the filesystem.
    in_flight: bool,
    /// Result of the most recently completed scan, tagged with its generation.
    last_result: Option<(u64, Arc<DiskBreakdown>)>,
    /// Highest scan generation whose value has been written (or superseded by
    /// a direct `tell` call).
    last_told_gen: u64,
}

/// Clears `in_flight` and wakes waiters if a leader panics mid-scan.
struct LeaderGuard<'a> {
    sf: &'a SingleFlight,
    completed: bool,
}

impl Drop for LeaderGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut state = self.sf.lock_state();
            state.in_flight = false;
            self.sf.done.notify_all();
        }
    }
}

impl SingleFlight {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, ScanState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run_or_join(&self, min_after: u64, scan: impl FnOnce() -> DiskBreakdown) -> MeasuredDisk {
        let mut state = self.lock_state();
        loop {
            if state.in_flight {
                let target_gen = state.generation;
                state = self
                    .done
                    .wait_while(state, |s| s.in_flight && s.generation == target_gen)
                    .unwrap_or_else(PoisonError::into_inner);
                if target_gen > min_after
                    && let Some((res_gen, ref breakdown)) = state.last_result
                    && res_gen == target_gen
                {
                    return MeasuredDisk {
                        generation: res_gen,
                        breakdown: Arc::clone(breakdown),
                    };
                }
                continue;
            }

            state.generation = state.generation.saturating_add(1);
            let my_gen = state.generation;
            state.in_flight = true;
            drop(state);

            let mut guard = LeaderGuard {
                sf: self,
                completed: false,
            };
            #[cfg(test)]
            {
                let hook = self
                    .leader_hook
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                if let Some(hook) = hook {
                    hook();
                }
            }
            let breakdown = Arc::new(scan());
            let mut state = self.lock_state();
            state.last_result = Some((my_gen, Arc::clone(&breakdown)));
            state.in_flight = false;
            guard.completed = true;
            self.done.notify_all();
            return MeasuredDisk {
                generation: my_gen,
                breakdown,
            };
        }
    }
}

impl DiskUse {
    /// For the service that keeps its files in `data_dir`.
    #[must_use]
    pub fn new(shared: &SharedDir, data_dir: &Path) -> Self {
        // One name for the folder, however it was written.
        let real = data_dir.canonicalize();
        let real = real.unwrap_or_else(|_| data_dir.to_path_buf());
        // Only the hash: the whole key can be as long as a name may be.
        let key = project_key(&real);
        let hash = key.rsplit('-').next().unwrap_or(&key);
        Self {
            shared: shared.clone(),
            own: format!("{hash}{FILE_SUFFIX}"),
            scans: Arc::default(),
        }
    }

    /// Runs `scan` to measure this service's disk usage, or waits for an
    /// already in-flight scan and returns its result instead of starting a
    /// second full walk. Results are never cached after a scan completes.
    pub fn measure(&self, scan: impl FnOnce() -> DiskBreakdown) -> MeasuredDisk {
        self.scans.run_or_join(0, scan)
    }

    /// Like [`Self::measure`], but guarantees the returned scan started after
    /// `after_gen` (waiting for any older in-flight scan to finish first).
    pub fn measure_after(
        &self,
        after_gen: u64,
        scan: impl FnOnce() -> DiskBreakdown,
    ) -> MeasuredDisk {
        self.scans.run_or_join(after_gen, scan)
    }

    /// Tells the others that this service uses `bytes`, superseding any older
    /// in-flight scan result.
    ///
    /// # Errors
    /// When it can't be written.
    pub fn tell(&self, bytes: u64) -> io::Result<()> {
        let _tell = self
            .scans
            .tell_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        {
            let mut state = self.scans.lock_state();
            state.last_told_gen = state.last_told_gen.max(state.generation);
        }
        self.write_bytes(bytes)
    }

    /// Tells the others about `bytes` from scan `generation`, skipping the
    /// write if a newer scan or direct [`Self::tell`] already superseded it.
    ///
    /// # Errors
    /// When it can't be written.
    pub fn tell_measured(&self, generation: u64, bytes: u64) -> io::Result<()> {
        let _tell = self
            .scans
            .tell_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        {
            let mut state = self.scans.lock_state();
            if generation <= state.last_told_gen {
                return Ok(());
            }
            state.last_told_gen = generation;
        }
        self.write_bytes(bytes)
    }

    fn write_bytes(&self, bytes: u64) -> io::Result<()> {
        let name = format!("{DISK_DIR}/{}", self.own);
        let bytes = bytes.to_string();
        if self.shared.read(&name).ok().flatten().as_deref() == Some(bytes.as_bytes()) {
            return Ok(());
        }
        let changing = self.shared.change()?;
        self.shared.write(&changing, &name, bytes.as_bytes())
    }

    /// Bytes that all other services use.
    ///
    /// # Errors
    /// When one of them can't be read: then nobody knows how much is left.
    pub fn elsewhere(&self) -> io::Result<u64> {
        let mut bytes: u64 = 0;
        for name in names_in(&self.shared, DISK_DIR)? {
            if name == self.own || !name.ends_with(FILE_SUFFIX) {
                continue;
            }
            let name = format!("{DISK_DIR}/{name}");
            let bad = |why: String| {
                let path = self.shared.path().join(&name);
                io::Error::other(format!("`{}` can't be read: {why}", path.display()))
            };
            let told = self
                .shared
                .read(&name)
                .map_err(|err| bad(err.to_string()))?;
            // Deleted since the list was read.
            let Some(told) = told else { continue };
            let told = String::from_utf8(told).ok().and_then(|t| t.parse().ok());
            bytes = bytes.saturating_add(told.ok_or_else(|| bad("it is no number".to_owned()))?);
        }
        Ok(bytes)
    }

    /// Number of full filesystem scans actually executed by a leader.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn scan_count(&self) -> u64 {
        self.scans.lock_state().generation
    }

    /// Installs a hook invoked on the leader thread right before scanning.
    #[cfg(test)]
    pub(crate) fn set_leader_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self
            .scans
            .leader_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = hook;
    }
}

#[cfg(all(test, unix))]
#[path = "disk_tests.rs"]
mod tests;
