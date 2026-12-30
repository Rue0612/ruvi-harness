//! `repo_map` over a real worktree: the committed files come from git's
//! objects through the confined reader and parser helper, and the files the
//! agent changed are read again in its Zone C, so the map shows the
//! worktree as it is now. Needs Ruvi's service, so it runs in Linux CI and is
//! skipped elsewhere.

mod service;
mod zone_c;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ruvi_harnessd::agent_find_uses::FindUses;
use ruvi_harnessd::agent_shell_cargo::TurnMode;
use ruvi_harnessd::agent_shell_git::{ShellGit, ZoneCGit};
use ruvi_harnessd::agent_surgical::{SurgicalReads, ZoneCReader};
use ruvi_harnessd::agent_surgical_map::SurgicalMap;
use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::supervisor::Supervisor;
use ruvi_harnessd::supervisor_surgical_map::WorktreeMap;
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

/// A function the agent added, a file it created and a file it deleted all
/// show in the map as they are now, before any commit.
#[test]
fn the_map_shows_the_worktree_as_it_is_now() {
    if !service::is_there("repo_map_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    host_git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("src/lib.rs"), "pub fn kept() {}\n").unwrap();
    fs::write(repo.join("src/old.rs"), "pub fn gone() {}\n").unwrap();
    host_git(&repo, &["add", "."]);
    host_git(&repo, &["commit", "-q", "-m", "first"]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let agent = store.create("agent").unwrap();
    let worktree = agent.path;
    fs::write(
        worktree.join("src/lib.rs"),
        "pub fn kept() {}\n\npub fn added() {\n    kept();\n}\n",
    )
    .unwrap();
    fs::write(worktree.join("src/new.rs"), "pub fn fresh() {}\n").unwrap();
    fs::remove_file(worktree.join("src/old.rs")).unwrap();
    let worktree = worktree.canonicalize().unwrap();

    let leases = Arc::new(Leases::default());
    let git = AgentGit::new(tmp.path().join("git"));
    store
        .sync_agent_git(&worktree, &agent.branch, &git)
        .unwrap();
    let zone = zone(&worktree, &git, &tmp.path().join("agent"), &leases);
    // Plan mode, the default: a map only reads.
    let mode = Arc::new(TurnMode::default());
    let git = Arc::new(ShellGit::new(
        Box::new(ZoneCGit {
            zone: Arc::clone(&zone),
        }),
        worktree.clone(),
        Arc::clone(&mode),
    ));
    let reads = Arc::new(SurgicalReads::new(
        Box::new(ZoneCReader { zone }),
        worktree.clone(),
        None,
    ));
    let supervisor = Supervisor::with_config(tmp.path().join("data"), HarnessConfig::default())
        .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
    let source = WorktreeMap::new(supervisor, worktree, git, reads);
    let uses = FindUses::new(Box::new(source.clone()));
    let map = SurgicalMap::new(Box::new(source));

    let text = map.repo_map(&json!({})).unwrap();

    assert!(text.starts_with("MAP 2 files, 3 symbols\n"), "{text}");
    for line in [
        "src/lib.rs",
        "  fn kept L1-1",
        "  fn added L3-5",
        "src/new.rs",
        "  fn fresh L1-1",
    ] {
        assert!(text.lines().any(|l| l == line), "{line} in {text}");
    }
    assert!(!text.contains("old.rs"), "{text}");
    assert!(!text.contains("gone"), "{text}");

    let answer = uses
        .answer(&json!({ "path": "src/lib.rs", "qualname": "kept" }))
        .unwrap();
    assert_eq!(
        answer,
        "USES kept in src/lib.rs: 1 found, 0 not sure\nsrc/lib.rs\n  fn added L3-5\n"
    );
}

/// Multi-page walks, prefix filters, and unindexed committed files fixed or
/// deleted in the worktree all produce exact `repo_map` output.
#[test]
fn multi_page_prefix_and_unindexed_worktree_walks() {
    if !service::is_there("repo_map_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(repo.join("crates/a/src")).unwrap();
    fs::create_dir_all(repo.join("crates/b/src")).unwrap();
    host_git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
    fs::write(repo.join("crates/a/src/a1.rs"), "pub fn alpha_one() {}\n").unwrap();
    fs::write(repo.join("crates/a/src/a2.rs"), "pub fn alpha_two() {}\n").unwrap();
    fs::write(repo.join("crates/a/src/bad.rs"), "pub fn broken( {\n").unwrap();
    fs::write(repo.join("crates/b/src/b1.rs"), "pub fn beta_one() {}\n").unwrap();
    host_git(&repo, &["add", "."]);
    host_git(&repo, &["commit", "-q", "-m", "first"]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let agent = store.create("agent").unwrap();
    let worktree = agent.path;
    // Dirty file outside `crates/a/` prefix.
    fs::write(
        worktree.join("crates/b/src/b1.rs"),
        "pub fn beta_two() {}\n",
    )
    .unwrap();
    let worktree = worktree.canonicalize().unwrap();

    let leases = Arc::new(Leases::default());
    let git = AgentGit::new(tmp.path().join("git"));
    store
        .sync_agent_git(&worktree, &agent.branch, &git)
        .unwrap();
    let zone = zone(&worktree, &git, &tmp.path().join("agent"), &leases);
    let mode = Arc::new(TurnMode::default());
    let git = Arc::new(ShellGit::new(
        Box::new(ZoneCGit {
            zone: Arc::clone(&zone),
        }),
        worktree.clone(),
        Arc::clone(&mode),
    ));
    let reads = Arc::new(SurgicalReads::new(
        Box::new(ZoneCReader { zone }),
        worktree.clone(),
        None,
    ));
    let supervisor = Supervisor::with_config(tmp.path().join("data"), HarnessConfig::default())
        .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
    let map = SurgicalMap::new(Box::new(WorktreeMap::new(
        supervisor,
        worktree.clone(),
        git,
        reads,
    )));

    // Multi-page walk under `crates/a/` sees both valid files and reports 1 unindexed.
    let mut after: Option<String> = None;
    let mut seen = Vec::new();
    for _ in 0..4 {
        let mut args = json!({ "path_prefix": "crates/a/", "max_bytes": 55 });
        if let Some(a) = &after {
            args["after"] = json!(a);
        }
        let page = map.repo_map(&args).unwrap();
        for path in ["crates/a/src/a1.rs", "crates/a/src/a2.rs"] {
            if page.lines().any(|line| line == path) {
                seen.push(path);
            }
        }
        assert!(!page.contains("crates/b/"), "{page}");
        after = page
            .lines()
            .find_map(|line| line.strip_prefix("next page: repo_map after="))
            .map(str::to_owned);
        if after.is_none() {
            break;
        }
    }
    assert_eq!(seen, ["crates/a/src/a1.rs", "crates/a/src/a2.rs"]);

    // Fixing `crates/a/src/bad.rs` in the worktree removes the unindexed count.
    fs::write(worktree.join("crates/a/src/bad.rs"), "pub fn fixed() {}\n").unwrap();
    let fixed = map
        .repo_map(&json!({ "path_prefix": "crates/a/" }))
        .unwrap();
    assert!(fixed.contains("fn fixed L1-1"), "{fixed}");
    assert!(!fixed.contains("could not be indexed"), "{fixed}");

    // Deleting `crates/a/src/bad.rs` keeps unindexed at 0.
    fs::remove_file(worktree.join("crates/a/src/bad.rs")).unwrap();
    let deleted = map
        .repo_map(&json!({ "path_prefix": "crates/a/" }))
        .unwrap();
    assert!(!deleted.contains("bad.rs"), "{deleted}");
    assert!(!deleted.contains("could not be indexed"), "{deleted}");
}
