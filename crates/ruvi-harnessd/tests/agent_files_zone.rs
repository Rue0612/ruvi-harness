//! `list_files`, `search_text` and `create_file` together in a real Zone C,
//! over a worktree with the git directory an agent gets. Needs Ruvi's service, so it
//! runs in Linux CI and is skipped elsewhere.

mod service;
mod zone_c;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harnessd::agent_file_create::FileCreates;
use ruvi_harnessd::agent_file_search::FileSearch;
use ruvi_harnessd::agent_shell_cargo::TurnMode;
use ruvi_harnessd::agent_surgical::{SurgicalReads, ZoneCReader};
use ruvi_harnessd::git::Git;
use ruvi_harnessd::worktrees::{AgentGit, WorktreeStore};
use serde_json::json;
use zone_c::{Leases, zone};

fn host_git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A created file is listed, found and seen by the user's git at once; an
/// ignored one is refused, and the sandbox's own files are not listed.
#[test]
fn a_created_file_is_listed_found_and_seen_by_git() {
    if !service::is_there("agent_files_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    host_git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    fs::write(repo.join("src/lib.rs"), "pub mod new;\n").unwrap();
    host_git(&repo, &["add", "."]);
    host_git(&repo, &["commit", "-q", "-m", "first"]);
    host_git(
        &repo,
        &["worktree", "add", "-q", "-b", "agent", "../worktree"],
    );
    let worktree = tmp.path().join("worktree").canonicalize().unwrap();
    fs::write(repo.join(".git/info/exclude"), "/private.txt\n").unwrap();
    let own_git = Git::in_worktree(&repo.join(".git/worktrees/worktree"), &worktree);
    let git = AgentGit::new(tmp.path().join("git"));
    WorktreeStore::open(&repo, &tmp.path().join("data"))
        .and_then(|store| store.sync_agent_git(&worktree, "agent", &git))
        .unwrap();
    let leases = Arc::new(Leases::default());
    let zone = zone(&worktree, &git, &tmp.path().join("agent"), &leases);
    let reader = ZoneCReader {
        zone: Arc::clone(&zone),
    };
    let reads = Arc::new(SurgicalReads::new(Box::new(reader), worktree.clone(), None));
    let mode = Arc::new(TurnMode::default());
    mode.set(ExecutionMode::Build);
    let creates = FileCreates::in_zone(&zone, &reads, own_git, &mode);
    let search = FileSearch::in_zone(&zone);

    let new = json!({ "path": "src/new/mod.rs", "text": "pub fn new() {}\n" });
    let answer = creates.create_file(&new).unwrap();
    assert!(
        answer.starts_with("CREATED src/new/mod.rs L1-1 sha256:"),
        "{answer}"
    );
    assert!(creates.create_file(&new).unwrap_err().contains("exists"));
    for path in ["out.log", "private.txt"] {
        let ignored = json!({ "path": path, "text": "x\n" });
        let err = creates.create_file(&ignored).unwrap_err();
        assert!(err.contains("ignores"), "{path}: {err}");
    }

    assert_eq!(
        search.list_files(&json!({})).unwrap(),
        "files: 3\n.gitignore\nsrc/lib.rs\nsrc/new/mod.rs"
    );
    let leases_before = leases.0.lock().unwrap().len();
    assert_eq!(
        search.search_text(&json!({ "text": "new" })).unwrap(),
        "matching lines: 2\nsrc/lib.rs:1:pub mod new;\nsrc/new/mod.rs:1:pub fn new() {}"
    );
    assert_eq!(
        &leases.0.lock().unwrap()[leases_before..],
        ["acquire probe-task", "release 1"],
        "search_text must run in a single Zone C console lease"
    );
    let status = Command::new("git")
        .args([
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--",
            "src",
        ])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(status.stdout).unwrap(),
        "?? src/new/mod.rs\n"
    );
}
