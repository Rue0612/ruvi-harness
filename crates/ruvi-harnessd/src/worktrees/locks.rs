//! PID-scoped crash locks for agent worktrees (Ruvi ADR 0008).
//!
//! While an agent owns a worktree, `ruvi-harnessd` locks it via
//! `git worktree lock --reason "ruvi-harness:pid:<pid>"`. On startup,
//! [`WorktreeStore::unlock_stale_locks`] unlocks worktrees whose recorded PID is
//! no longer alive while leaving live agent locks and manual user locks untouched.

use super::{WorktreeError, WorktreeStore};

/// Reason prefix written to `git worktree lock --reason` for daemon-owned locks.
pub const LOCK_REASON_PREFIX: &str = "ruvi-harness:pid:";

/// Formats the canonical lock reason string for `pid`.
#[must_use]
pub fn format_pid_lock_reason(pid: u32) -> String {
    format!("{LOCK_REASON_PREFIX}{pid}")
}

/// Extracts a non-zero daemon-managed PID from `reason`, if it was created by
/// [`format_pid_lock_reason`]. Manual user locks return `None`.
#[must_use]
pub fn parse_pid_lock_reason(reason: &str) -> Option<u32> {
    reason
        .trim()
        .strip_prefix(LOCK_REASON_PREFIX)?
        .parse::<u32>()
        .ok()
        .filter(|&pid| pid > 0)
}

/// Reports whether `pid` is currently alive (fail-safe `true` if uncertain).
#[must_use]
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let Ok(raw) = i32::try_from(pid) else {
            return true;
        };
        let Some(pid) = rustix::process::Pid::from_raw(raw) else {
            return false;
        };
        matches!(
            rustix::process::test_kill_process(pid),
            Ok(()) | Err(rustix::io::Errno::PERM)
        )
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let Ok(output) = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
        else {
            return true;
        };
        if output.status.success() {
            return true;
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        stderr.contains("Operation not permitted")
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

impl WorktreeStore {
    /// Locks `id` in Git using a PID reason tag (`ruvi-harness:pid:<pid>`).
    pub fn lock_for_pid(&self, id: &str, pid: u32) -> Result<(), WorktreeError> {
        let entry = self.get(id)?;
        if entry.missing {
            return Err(WorktreeError::Gone(entry.id));
        }
        if let Some(reason) = entry.locked_reason {
            return Err(WorktreeError::Locked {
                id: entry.id,
                reason,
            });
        }
        let reason = format_pid_lock_reason(pid);
        let path_text = entry.path.to_string_lossy();
        self.repo()
            .run(&["worktree", "lock", "--reason", &reason, "--", &path_text])?;
        Ok(())
    }

    /// Unlocks worktree `id` in Git.
    pub fn unlock(&self, id: &str) -> Result<(), WorktreeError> {
        let entry = self.get(id)?;
        if entry.missing {
            return Err(WorktreeError::Gone(entry.id));
        }
        let path_text = entry.path.to_string_lossy();
        self.repo().run(&["worktree", "unlock", "--", &path_text])?;
        Ok(())
    }

    /// Unlocks any daemon-locked worktree whose recorded owner PID has died.
    pub fn unlock_stale_locks(&self) -> Result<Vec<String>, WorktreeError> {
        self.unlock_stale_locks_with(is_pid_alive)
    }

    /// Variant of [`Self::unlock_stale_locks`] parameterized by a liveness probe
    /// for deterministic unit testing.
    pub fn unlock_stale_locks_with(
        &self,
        mut is_alive: impl FnMut(u32) -> bool,
    ) -> Result<Vec<String>, WorktreeError> {
        let mut unlocked = Vec::new();
        for wt in self.list()? {
            if wt.missing {
                continue;
            }
            let Some(pid) = wt.locked_reason.as_deref().and_then(parse_pid_lock_reason) else {
                continue;
            };
            if is_alive(pid) {
                continue;
            }
            let path_text = wt.path.to_string_lossy();
            self.repo().run(&["worktree", "unlock", "--", &path_text])?;
            unlocked.push(wt.id);
        }
        Ok(unlocked)
    }
}
