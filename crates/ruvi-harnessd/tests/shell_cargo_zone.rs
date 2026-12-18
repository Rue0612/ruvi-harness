//! `shell_cargo` for real: cargo runs offline in Zone C (bwrap + Landlock)
//! with the daemon's toolchain, the agent's own target dir and a console
//! lease that is always returned.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use ruvi_harness_sandbox::{ExecutionMode, ZoneLauncher};
use ruvi_harnessd::agent_shell_cargo::{ShellCargo, TurnMode};
use ruvi_harnessd::agent_shell_cargo_zone::{CommandLeases, ZoneCCargo};
use serde_json::json;

/// Leases handed out and returned, in order.
#[derive(Debug, Default)]
struct Leases(Mutex<Vec<String>>);

impl CommandLeases for Leases {
    fn acquire(&self, task_id: &str) -> Result<u64, String> {
        self.0.lock().unwrap().push(format!("acquire {task_id}"));
        Ok(1)
    }

    fn release(&self, lease_id: u64) {
        self.0.lock().unwrap().push(format!("release {lease_id}"));
    }
}

fn bwrap_works() -> bool {
    Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|s| s.success())
}

fn write_crate(root: &Path, lib: &str) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), lib).unwrap();
}

/// A dependency-free crate checks cleanly offline; after an edit that does
/// not compile, the agent reads the compiler error in the compact answer.
/// Each run takes one console lease and returns it.
#[test]
fn cargo_check_runs_in_zone_c() {
    if !cfg!(target_os = "linux") || !bwrap_works() {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none() || !cfg!(target_os = "linux"),
            "bwrap must work in CI"
        );
        println!("skipped shell_cargo_zone: bwrap is missing or not permitted");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("worktree");
    let git_dir = tmp.path().join("git");
    std::fs::create_dir_all(&git_dir).unwrap();
    write_crate(&worktree, "pub fn answer() -> u32 {\n    42\n}\n");
    let path_var = std::env::var_os("PATH");
    let leases = Arc::new(Leases::default());
    let console = ZoneCCargo {
        launcher: ZoneLauncher::new(
            PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")),
            path_var.as_deref(),
        ),
        leases: Arc::clone(&leases) as Arc<dyn CommandLeases>,
        task_id: "probe-task".to_owned(),
        worktree: worktree.clone(),
        git_common_dir: git_dir,
        console_dir: tmp.path().join("agent/console"),
        target_dir: tmp.path().join("agent/target"),
        home: std::env::var_os("HOME").map(PathBuf::from),
        path_var,
        seq: AtomicU64::new(0),
    };
    let mode = Arc::new(TurnMode::default());
    mode.set(ExecutionMode::Build);
    let tool = ShellCargo::new(Box::new(console), worktree.clone(), mode);

    let clean = tool.execute(&json!({ "args": ["check"] })).unwrap();
    assert!(
        clean.compact.ends_with("cargo exited with status 0"),
        "{}\n--- full ---\n{}",
        clean.compact,
        clean.full
    );
    assert!(tmp.path().join("agent/target").is_dir(), "own target dir");

    write_crate(
        &worktree,
        "pub fn answer() -> u32 {\n    \"forty-two\"\n}\n",
    );
    let broken = tool.execute(&json!({ "args": ["check"] })).unwrap();
    assert!(broken.compact.contains("E0308"), "{}", broken.compact);
    assert!(broken.compact.contains("src/lib.rs"), "{}", broken.compact);
    assert!(broken.compact.len() < broken.full.len());

    assert_eq!(
        *leases.0.lock().unwrap(),
        [
            "acquire probe-task",
            "release 1",
            "acquire probe-task",
            "release 1"
        ]
    );
    let console_dirs = std::fs::read_dir(tmp.path().join("agent/console"))
        .unwrap()
        .count();
    assert_eq!(console_dirs, 0, "per-command temp dirs are removed");
}
