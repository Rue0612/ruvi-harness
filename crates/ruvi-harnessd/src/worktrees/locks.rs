//! PID-scoped crash locks for agent worktrees (Ruvi ADR 0008).
//!
//! While an agent runs, `ruvi-harnessd` locks its worktree via
//! `git worktree lock --reason "ruvi-harness:pid:<pid>"`, so git itself refuses
//! to remove it ([`AgentLock`]). A lock left by a daemon that died goes before
//! the worktree is used or removed again; those of live daemons and of the
//! user stay.

use super::{AgentWorktree, WorktreeError, WorktreeStore};

/// Reason prefix written to `git worktree lock --reason` for daemon-owned locks.
pub const LOCK_REASON_PREFIX: &str = "ruvi-harness:pid:";
/// How the name of the daemon's process starts.
const DAEMON_PROGRAM: &str = "ruvi-harnessd";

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

/// Whether the daemon that made a lock as `pid` still runs. After a restart of
/// the computer another program can have its number.
fn is_daemon_alive(pid: u32) -> bool {
    is_pid_alive(pid) && (pid == std::process::id() || may_be_daemon(pid))
}

/// Whether `pid` can be a daemon. `true` when that is not known.
fn may_be_daemon(pid: u32) -> bool {
    // Linux only: elsewhere the file is missing.
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .map_or(true, |name| name.starts_with(DAEMON_PROGRAM))
}

/// The lock on the worktree of a running agent. Dropping it unlocks.
#[derive(Debug)]
pub struct AgentLock {
    store: WorktreeStore,
    worktree: AgentWorktree,
}

impl Drop for AgentLock {
    fn drop(&mut self) {
        if let Err(err) = self.store.unlock_entry(&self.worktree) {
            eprintln!(
                "ruvi-harnessd: the worktree of `{}` stays locked: {err}",
                self.worktree.id
            );
        }
    }
}

impl WorktreeStore {
    /// Locks the worktree of the agent `id` while it runs. `None` when the
    /// user locked it already, which protects it too. The caller has the hold
    /// of the agent's chat.
    pub fn lock_for_agent(&self, id: &str) -> Result<Option<AgentLock>, WorktreeError> {
        self.unlock_left(id)?;
        let worktree = self.get(id)?;
        if let Some(reason) = &worktree.locked_reason
            && parse_pid_lock_reason(reason).is_none()
        {
            return Ok(None);
        }
        self.lock_for_pid(id, std::process::id())?;
        Ok(Some(AgentLock {
            store: self.clone(),
            worktree,
        }))
    }

    /// Unlocks the worktree `id` when no running agent has its lock. The
    /// caller has the hold of the agent's chat, so none of this daemon does.
    pub fn unlock_left(&self, id: &str) -> Result<(), WorktreeError> {
        let Some(worktree) = self.list()?.into_iter().find(|w| w.id == id) else {
            return Ok(());
        };
        let reason = worktree.locked_reason.as_deref();
        match reason.and_then(parse_pid_lock_reason) {
            Some(pid) if pid == std::process::id() || !is_daemon_alive(pid) => {
                self.unlock_entry(&worktree)
            }
            _ => Ok(()),
        }
    }

    fn unlock_entry(&self, worktree: &AgentWorktree) -> Result<(), WorktreeError> {
        let path = worktree.path.to_string_lossy();
        self.repo().run(&["worktree", "unlock", "--", &path])?;
        Ok(())
    }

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
        self.unlock_entry(&entry)
    }

    /// Unlocks any daemon-locked worktree whose recorded owner PID has died.
    pub fn unlock_stale_locks(&self) -> Result<Vec<String>, WorktreeError> {
        self.unlock_stale_locks_with(is_daemon_alive)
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
            self.unlock_entry(&wt)?;
            unlocked.push(wt.id);
        }
        Ok(unlocked)
    }
}
