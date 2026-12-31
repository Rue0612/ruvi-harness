//! Shared setup of the Zone C console integration tests.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use ruvi_harness_sandbox::{RunStop, Sandboxes};
use ruvi_harnessd::agent_zone_c::{Caller, CommandLeases, ZoneCCommand};
use ruvi_harnessd::line::Waiter;
use ruvi_harnessd::quotas::LeaseKind;
use ruvi_harnessd::worktrees::AgentGit;

/// Leases handed out and returned, in order.
#[derive(Debug, Default)]
pub struct Leases(pub Mutex<Vec<String>>);

impl CommandLeases for Leases {
    fn wait(
        &self,
        kind: LeaseKind,
        (task_id, _): (&str, bool),
        _who: &dyn Waiter,
    ) -> Result<u64, String> {
        self.acquire(kind, task_id)
    }

    fn acquire(&self, _kind: LeaseKind, task_id: &str) -> Result<u64, String> {
        self.0.lock().unwrap().push(format!("acquire {task_id}"));
        Ok(1)
    }

    fn release(&self, lease_id: u64) {
        self.0.lock().unwrap().push(format!("release {lease_id}"));
    }
}

/// The agent's Zone C for `worktree`, with its directories under `agent_dir`.
/// A `git` that was never filled becomes an empty directory.
pub fn zone(
    worktree: &Path,
    git: &AgentGit,
    agent_dir: &Path,
    leases: &Arc<Leases>,
) -> Arc<ZoneCCommand> {
    if !git.zone().link.exists() {
        std::fs::create_dir_all(git.zone().dir).unwrap();
        std::fs::write(git.zone().link, "").unwrap();
    }
    let path_var = std::env::var_os("PATH");
    Arc::new(ZoneCCommand {
        sandboxes: Sandboxes::new(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd"))),
        leases: Arc::clone(leases) as Arc<dyn CommandLeases>,
        task_id: "probe-task".to_owned(),
        worktree: worktree.to_path_buf(),
        git: git.clone(),
        console_dir: agent_dir.join("console"),
        canary_env_file: None,
        path_var,
        seq: AtomicU64::new(0),
        stop: RunStop::default(),
        secret_index: None,
        caller: Caller::Review,
    })
}
