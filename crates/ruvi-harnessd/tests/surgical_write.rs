//! The edit tools' writer in a real Zone C: it writes a worktree file, and a
//! link inside the worktree cannot carry the write outside it, because the
//! kernel confines Zone C's writes. Needs bwrap, so it runs in Linux CI and
//! is skipped elsewhere.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use ruvi_harness_sandbox::ZoneLauncher;
use ruvi_harnessd::agent_surgical_edit::{FileWriter, ZoneCWriter};
use ruvi_harnessd::agent_zone_c::{CommandLeases, ZoneCCommand};

/// Whether Zone C can run here; Linux CI must be able to, so there a
/// missing `bwrap` fails the test instead of skipping it.
fn zone_c_available() -> bool {
    let works = Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|s| s.success());
    if !works {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "bwrap must work in CI"
        );
        println!("skipped surgical_write: bwrap is missing or not permitted");
    }
    works
}

/// Grants every lease.
#[derive(Debug)]
struct NoQuota;

impl CommandLeases for NoQuota {
    fn acquire(&self, _task_id: &str) -> Result<u64, String> {
        Ok(1)
    }
    fn release(&self, _lease_id: u64) {}
}

fn writer(worktree: &Path, git_dir: &Path, console: &Path) -> ZoneCWriter {
    let path_var = std::env::var_os("PATH");
    ZoneCWriter {
        zone: Arc::new(ZoneCCommand {
            launcher: ZoneLauncher::new(
                PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")),
                path_var.as_deref(),
            ),
            leases: Arc::new(NoQuota),
            task_id: "probe-1".to_owned(),
            worktree: worktree.to_path_buf(),
            git_common_dir: git_dir.to_path_buf(),
            console_dir: console.to_path_buf(),
            canary_env_file: None,
            path_var,
            seq: AtomicU64::new(0),
        }),
    }
}

/// The writer replaces a worktree file with exactly the bytes it is given.
#[test]
fn writes_a_worktree_file() {
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());
    fs::write(wt.join("lib.rs"), "old\n").unwrap();

    writer(&wt, &git, &console)
        .write("lib.rs", b"new\n")
        .unwrap();

    assert_eq!(fs::read_to_string(wt.join("lib.rs")).unwrap(), "new\n");
}

/// A link in the worktree pointing outside it cannot take the write there.
#[test]
fn a_link_out_of_the_worktree_is_not_written_through() {
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());
    let outside = tmp.path().join("outside.txt");
    fs::write(&outside, "mine\n").unwrap();
    std::os::unix::fs::symlink(&outside, wt.join("link.txt")).unwrap();

    let result = writer(&wt, &git, &console).write("link.txt", b"taken\n");

    assert!(result.is_err());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "mine\n");
}

fn dirs(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let wt = root.join("wt");
    let git = root.join("git");
    let console = root.join("console");
    for dir in [&wt, &git, &console] {
        fs::create_dir_all(dir).unwrap();
    }
    (
        wt.canonicalize().unwrap(),
        git.canonicalize().unwrap(),
        console.canonicalize().unwrap(),
    )
}
