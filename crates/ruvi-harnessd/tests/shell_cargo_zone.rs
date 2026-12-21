//! `shell_cargo` for real: cargo runs offline in Zone C (bwrap + Landlock)
//! with the daemon's toolchain, the agent's own target dir and a console
//! lease that is always returned.

mod zone_c;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, ExecutionMode};
use ruvi_harnessd::agent_shell_cargo::{ShellCargo, TurnMode};
use ruvi_harnessd::agent_shell_cargo_zone::ZoneCCargo;
use serde_json::json;
use zone_c::{Leases, zone, zone_c_available};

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
    if !zone_c_available("shell_cargo_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("worktree");
    let git_dir = tmp.path().join("git");
    std::fs::create_dir_all(&git_dir).unwrap();
    write_crate(&worktree, "pub fn answer() -> u32 {\n    42\n}\n");
    let leases = Arc::new(Leases::default());
    let console = ZoneCCargo {
        zone: zone(&worktree, &git_dir, &tmp.path().join("agent"), &leases),
        target_dir: tmp.path().join("agent/target"),
        home: std::env::var_os("HOME").map(PathBuf::from),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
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
