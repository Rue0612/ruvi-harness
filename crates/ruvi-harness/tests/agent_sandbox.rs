//! An agent confined by `ruvi-harness sandbox-exec` to its own worktree:
//! it can change its worktree and read the repository, and nothing else.

#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output};

use ruvi_harness::sandbox::{AgentSandbox, SANDBOX_FAILURE_EXIT};
use ruvi_harness::worktrees::{AgentGit, AgentWorktree, WorktreeStore};

const HARNESS: &str = env!("CARGO_BIN_EXE_ruvi-harness");

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", ruvi_harness::git::NO_GLOBAL_CONFIG)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    repo: std::path::PathBuf,
    store: WorktreeStore,
    agent: AgentWorktree,
    agent_git: AgentGit,
    other: AgentWorktree,
    tmp_dir: std::path::PathBuf,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet"]);
    std::fs::write(repo.join("README"), "hello\n").unwrap();
    git(&repo, &["add", "README"]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let agent = store.create("agent").unwrap();
    let other = store.create("other").unwrap();
    let agent_git = AgentGit::new(tmp.path().join("agent-git"));
    store
        .sync_agent_git(&agent.path, &agent.branch, &agent_git)
        .unwrap();
    let tmp_dir = tmp.path().join("agent-tmp");
    std::fs::create_dir_all(&tmp_dir).unwrap();
    Fixture {
        _tmp: tmp,
        repo,
        store,
        agent,
        agent_git,
        other,
        tmp_dir,
    }
}

/// Runs `script` with `sh` as the confined agent. `None` when this kernel has
/// no Landlock (the trampoline refuses to run, which is tested here too).
fn as_agent(f: &Fixture, script: &str) -> Option<Output> {
    let path = std::env::var_os("PATH");
    let sandbox = AgentSandbox {
        worktree: &f.agent.path,
        git_dir: f.agent_git.zone().dir,
        tmp_dir: &f.tmp_dir,
        path_var: path.as_deref(),
        home: None,
        network: false,
    };
    let args = [OsString::from("-c"), OsString::from(script)];
    let out = sandbox
        .command(Path::new(HARNESS), "sh".as_ref(), &args)
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(SANDBOX_FAILURE_EXIT) && stderr.contains("Landlock is not") {
        eprintln!("skipped: {stderr}");
        return None;
    }
    assert!(stderr.contains("landlock abi"), "{stderr}");
    Some(out)
}

#[test]
fn the_agent_changes_its_worktree_and_reads_the_repository() {
    let f = fixture();
    let Some(out) = as_agent(
        &f,
        "echo change >> README && echo new > notes.txt && git status --porcelain && git log --oneline",
    ) else {
        return;
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout.contains(" M README") && stdout.contains("?? notes.txt"),
        "{stdout}"
    );
    assert!(
        stdout.contains("init"),
        "git log reads the version it started from: {stdout}"
    );
}

#[test]
fn the_agent_cannot_commit_or_touch_anything_else() {
    let f = fixture();
    let attempts = [
        format!("echo x > {}/README", f.repo.display()),
        format!("echo x > {}/README", f.other.path.display()),
        format!("echo x > {}/config", f.agent_git.zone().dir.display()),
        format!("cat {}/config", f.store.common_dir().display()),
        "git -c user.name=a -c user.email=a@b commit --allow-empty -m escape".to_owned(),
        "git branch escape".to_owned(),
        format!("cat {}", Path::new(HARNESS).display()),
    ];
    for attempt in attempts {
        let Some(out) = as_agent(&f, &attempt) else {
            return;
        };
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "should be refused: {attempt}");
        // Refused by the sandbox, not by some other failure on the way.
        assert!(
            ["Permission denied", "Operation not permitted", "Read-only"]
                .iter()
                .any(|denied| stderr.contains(denied)),
            "{attempt}: {stderr}"
        );
        assert!(!stderr.contains(".gitconfig"), "{attempt}: {stderr}");
    }
    assert_eq!(
        std::fs::read_to_string(f.repo.join("README")).unwrap(),
        "hello\n"
    );
    assert_eq!(git(&f.repo, &["rev-list", "--all", "--count"]).trim(), "1");
    assert!(!git(&f.repo, &["branch", "--list", "escape"]).contains("escape"));
    let harness = git(f.store.common_dir(), &["branch", "--list", "escape"]);
    assert!(!harness.contains("escape"));
}

#[test]
fn the_harness_checkpoints_what_the_agent_did() {
    let f = fixture();
    if as_agent(&f, "echo work > work.txt").is_none() {
        return;
    }
    let identity = ruvi_harness::config::HarnessConfig::default().identity();
    let commit = f
        .store
        .checkpoint(&f.agent.id, "Checkpoint", &identity)
        .unwrap();
    assert!(commit.is_some(), "the agent's change was committed");
    let files = git(
        f.store.common_dir(),
        &["show", "--name-only", "--format=", &f.agent.branch],
    );
    assert_eq!(files.trim(), "work.txt");
}
