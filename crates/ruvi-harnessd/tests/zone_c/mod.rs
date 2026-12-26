//! Shared setup of the Zone C console integration tests.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use ruvi_harness_sandbox::{RunStop, ZoneLauncher};
use ruvi_harnessd::agent_zone_c::{CommandLeases, ZoneCCommand};
use ruvi_harnessd::worktrees::AgentGit;

/// Leases handed out and returned, in order.
#[derive(Debug, Default)]
pub struct Leases(pub Mutex<Vec<String>>);

impl CommandLeases for Leases {
    fn acquire(&self, task_id: &str) -> Result<u64, String> {
        self.0.lock().unwrap().push(format!("acquire {task_id}"));
        Ok(1)
    }

    fn release(&self, lease_id: u64) {
        self.0.lock().unwrap().push(format!("release {lease_id}"));
    }
}

/// Whether Zone C can run here. Linux CI must be able to: there a missing
/// `bwrap` fails the test instead of skipping it.
pub fn zone_c_available(test: &str) -> bool {
    let works = cfg!(target_os = "linux")
        && Command::new("bwrap")
            .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
            .status()
            .is_ok_and(|s| s.success());
    if !works {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none() || !cfg!(target_os = "linux"),
            "bwrap must work in CI"
        );
        println!("skipped {test}: bwrap is missing or not permitted");
    }
    works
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
        launcher: ZoneLauncher::new(
            PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")),
            path_var.as_deref(),
        ),
        leases: Arc::clone(leases) as Arc<dyn CommandLeases>,
        task_id: "probe-task".to_owned(),
        worktree: worktree.to_path_buf(),
        git: git.clone(),
        console_dir: agent_dir.join("console"),
        canary_env_file: None,
        path_var,
        seq: AtomicU64::new(0),
        stop: RunStop::default(),
    })
}
