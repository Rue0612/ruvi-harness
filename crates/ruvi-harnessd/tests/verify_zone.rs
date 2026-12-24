//! The `verify` tool's file programs for real: changed files are hashed and
//! read inside the agent's Zone C, so a symlink that points out of the
//! worktree reads nothing and the daemon never opens a worktree file.

mod zone_c;

use std::fs;
use std::path::Path;
use std::process::Command;

use collective::verify::fingerprint::is_sha256_hex;
use ruvi_harnessd::agent_surgical::{FileReader, ZoneCReader};
use ruvi_harnessd::agent_verify::{HASH_PROGRAM, READ_PROGRAM, ZoneCProgram};
use ruvi_harnessd::agent_zone_c::CommandConsole;
use ruvi_harnessd::worktrees::{AgentGit, WorktreeStore};
use zone_c::{Leases, zone, zone_c_available};

fn host_git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A file inside the worktree is hashed and read; a symlink to a file
/// outside it is neither, because Zone C does not mount that file.
#[test]
fn files_are_read_in_zone_c_and_outside_links_fail() {
    if !zone_c_available("verify_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let worktree = tmp.path().join("worktree");
    fs::create_dir_all(&repo).unwrap();
    host_git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("README"), "r\n").unwrap();
    host_git(&repo, &["add", "."]);
    host_git(&repo, &["commit", "-q", "-m", "first"]);
    host_git(
        &repo,
        &["worktree", "add", "-q", "-b", "agent", "../worktree"],
    );
    fs::write(worktree.join("main.rs"), "fn main() {}\n").unwrap();
    let secret = tmp.path().join("secret.rs");
    fs::write(&secret, "SECRET\n").unwrap();
    std::os::unix::fs::symlink(&secret, worktree.join("leak.rs")).unwrap();

    let leases = std::sync::Arc::new(Leases::default());
    let git = AgentGit::new(tmp.path().join("git"));
    WorktreeStore::open(&repo, &tmp.path().join("data"))
        .and_then(|store| store.sync_agent_git(&worktree, "agent", &git))
        .unwrap();
    let zone = zone(&worktree, &git, &tmp.path().join("agent"), &leases);
    let program = |program| ZoneCProgram {
        zone: std::sync::Arc::clone(&zone),
        program,
    };
    let args = |list: &[&str]| list.iter().map(|&arg| arg.to_owned()).collect::<Vec<_>>();

    let hashed = program(HASH_PROGRAM)
        .run(&args(&["-z", "--", "main.rs", "leak.rs"]))
        .unwrap();
    assert!(hashed.stdout.contains("  main.rs\0"), "{hashed:?}");
    assert!(!hashed.stdout.contains("leak.rs"), "{hashed:?}");
    let digest = hashed.stdout.split("  ").next().unwrap();
    assert!(is_sha256_hex(digest), "{hashed:?}");

    let read = program(READ_PROGRAM)
        .run(&args(&["-c", "100", "--", "main.rs"]))
        .unwrap();
    assert_eq!(read.stdout, "fn main() {}\n");
    let leaked = program(READ_PROGRAM)
        .run(&args(&["-c", "100", "--", "leak.rs"]))
        .unwrap();
    assert!(!leaked.stdout.contains("SECRET"), "{leaked:?}");
    assert_ne!(leaked.exit_code, Some(0));

    fs::write(worktree.join("extra.rs"), "pub fn extra() {}\n").unwrap();
    let leases_before = leases.0.lock().unwrap().len();
    let batch_reader = ZoneCReader {
        zone: std::sync::Arc::clone(&zone),
    };
    let batch = batch_reader.read_batch(&["main.rs", "leak.rs", "extra.rs"], 100);
    assert_eq!(batch.len(), 3);
    assert_eq!(batch[0].as_deref(), Ok(&b"fn main() {}\n"[..]));
    assert!(batch[1].is_err(), "{batch:?}");
    assert_eq!(batch[2].as_deref(), Ok(&b"pub fn extra() {}\n"[..]));
    // One acquire + one release for all 3 files in the batch.
    assert_eq!(leases.0.lock().unwrap().len() - leases_before, 2);
}
