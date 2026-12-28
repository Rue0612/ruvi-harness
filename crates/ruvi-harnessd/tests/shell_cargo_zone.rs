//! `shell_cargo` for real: cargo runs offline in Zone C (a sandbox of Ruvi's service)
//! with the daemon's toolchain, the agent's own target dir and a console
//! lease that is always returned.

mod service;
mod zone_c;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, ExecutionMode};
use ruvi_harnessd::agent_shell_cargo::{ShellCargo, TurnMode};
use ruvi_harnessd::agent_shell_cargo_zone::ZoneCCargo;
use ruvi_harnessd::worktrees::AgentGit;
use serde_json::json;
use zone_c::{Leases, zone};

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
    if !service::is_there("shell_cargo_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("worktree");
    let git = AgentGit::new(tmp.path().join("git"));
    write_crate(&worktree, "pub fn answer() -> u32 {\n    42\n}\n");
    let leases = Arc::new(Leases::default());
    let console = ZoneCCargo {
        zone: zone(&worktree, &git, &tmp.path().join("agent"), &leases),
        target_dir: tmp.path().join("agent/target"),
        home: std::env::var_os("HOME").map(PathBuf::from),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        incremental: false,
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

/// Says, in cargo's output, what a build script can read of the home.
const HOME_PROBE: &str = r#"fn main() {
    let home = std::env::var("HOME").unwrap();
    for name in ["credentials.toml", "credentials", "config.toml", "registry/seen"] {
        let read = std::fs::read_to_string(format!("{home}/.cargo/{name}"));
        let answer = if read.is_ok() { "readable" } else { "hidden" };
        println!("cargo::warning={name} is {answer}");
    }
}
"#;

/// Code of the project sees cargo's downloads, never the files of the
/// home that can hold registry tokens.
#[test]
fn build_scripts_cannot_read_cargo_credentials() {
    if !service::is_there("shell_cargo_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(home.join(".cargo/registry")).unwrap();
    for name in [
        "credentials.toml",
        "credentials",
        "config.toml",
        "registry/seen",
    ] {
        std::fs::write(home.join(".cargo").join(name), "# probe\n").unwrap();
    }
    let real_home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let toolchains =
        std::env::var_os("RUSTUP_HOME").map_or_else(|| real_home.join(".rustup"), PathBuf::from);
    std::os::unix::fs::symlink(toolchains, home.join(".rustup")).unwrap();

    let worktree = tmp.path().join("worktree");
    let git = AgentGit::new(tmp.path().join("git"));
    write_crate(&worktree, "");
    std::fs::write(worktree.join("build.rs"), HOME_PROBE).unwrap();
    let leases = Arc::new(Leases::default());
    let console = ZoneCCargo {
        zone: zone(&worktree, &git, &tmp.path().join("agent"), &leases),
        target_dir: tmp.path().join("agent/target"),
        home: Some(home),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        incremental: false,
    };
    let mode = Arc::new(TurnMode::default());
    mode.set(ExecutionMode::Build);
    let tool = ShellCargo::new(Box::new(console), worktree, mode);

    let output = tool.execute(&json!({ "args": ["check"] })).unwrap().full;
    for name in ["credentials.toml", "credentials", "config.toml"] {
        assert!(output.contains(&format!("{name} is hidden")), "{output}");
    }
    assert!(output.contains("registry/seen is readable"), "{output}");
}
