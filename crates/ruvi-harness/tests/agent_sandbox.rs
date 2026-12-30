//! An agent confined to its own worktree:
//! it can change its worktree and read the repository, and nothing else.

#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harness::sandbox::{
    DEFAULT_CONSOLE_TIMEOUT, ResourceLimits, RunOutcome, RunStop, Sandboxes, ZoneCSpec,
};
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

/// What a program says of a file it may not touch, or that the sandbox hides.
const REFUSALS: [&str; 5] = [
    "Permission denied",
    "Operation not permitted",
    "Read-only",
    "No such file",
    "Directory nonexistent",
];

struct Fixture {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    store: WorktreeStore,
    agent: AgentWorktree,
    agent_git: AgentGit,
    other: AgentWorktree,
    tmp_dir: PathBuf,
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

/// Runs `script` with `sh` in a sandbox of the harness. `None` without Ruvi's
/// service to make it.
fn as_agent(f: &Fixture, script: &str) -> Option<RunOutcome> {
    as_agent_until(f, script, &RunStop::default())
}

/// Like [`as_agent`], until `stop` ends it.
fn as_agent_until(f: &Fixture, script: &str, stop: &RunStop) -> Option<RunOutcome> {
    let sandboxes = Sandboxes::new(PathBuf::from(HARNESS));
    if !sandboxes.available() {
        let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
        assert!(!in_ci, "Ruvi's service must run in CI");
        eprintln!("skipped: no service of Ruvi");
        return None;
    }
    let path = std::env::var_os("PATH");
    let spec = ZoneCSpec {
        worktree: &f.agent.path,
        git: f.agent_git.zone(),
        tmp_dir: &f.tmp_dir,
        cargo_target_dir: None,
        canary_env_file: None,
        fixed_files: &[],
        path_var: path.as_deref(),
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[("LC_ALL", "C")],
        secret_index: None,
    };
    let args = [OsString::from("-c"), OsString::from(script)];
    Some(
        sandboxes
            .run_zone_c_until(&spec, "sh".as_ref(), &args, None, stop)
            .unwrap(),
    )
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
    assert_eq!(out.exit_code, Some(0), "{out:?}");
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
    let targets = [
        f.repo.join("README"),
        f.other.path.join("README"),
        f.agent_git.zone().dir.join("config"),
        f.store.common_dir().join("config"),
    ];
    // They are there, so a program that finds none was kept from them.
    assert!(targets.iter().all(|path| path.is_file()), "{targets:?}");
    let [project, other, own_config, project_config] =
        targets.map(|path| path.display().to_string());
    let attempts = [
        format!("echo x > {project}"),
        format!("echo x > {other}"),
        format!("echo x > {own_config}"),
        format!("cat {project_config}"),
        "git -c user.name=a -c user.email=a@b commit --allow-empty -m escape".to_owned(),
        "git branch escape".to_owned(),
        format!("cat {HARNESS}"),
    ];
    for attempt in attempts {
        let Some(out) = as_agent(&f, &attempt) else {
            return;
        };
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_ne!(out.exit_code, Some(0), "should be refused: {attempt}");
        // Refused by the sandbox, not by some other failure on the way.
        assert!(
            REFUSALS.iter().any(|refusal| stderr.contains(refusal)),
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

/// Why: whoever reads the outcome takes a code for the program's own answer.
#[test]
fn a_command_that_was_stopped_has_no_exit_code() {
    let f = fixture();
    let stop = RunStop::default();
    let stopper = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        stopper.stop();
    });
    let Some(out) = as_agent_until(&f, "sleep 600", &stop) else {
        return;
    };
    assert_eq!(out.exit_code, None);
    assert!(!out.timed_out);
}
