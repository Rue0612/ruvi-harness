//! `shell_git` for real against a hostile repository: git runs offline in
//! Zone C in the agent's worktree, and the programs the repository configures
//! (`fsmonitor`, pager, external diff, textconv) never run.

mod zone_c;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use ruvi_harnessd::agent_shell_cargo::TurnMode;
use ruvi_harnessd::agent_shell_git::{ShellGit, ZoneCGit};
use ruvi_harnessd::worktrees::{AgentGit, WorktreeStore};
use serde_json::json;
use zone_c::{Leases, zone, zone_c_available};

/// Programs the hostile configuration names (hook name, config key); each
/// would create a marker file.
const HOSTILE_HOOKS: &[(&str, &str)] = &[
    ("fsmonitor", "core.fsmonitor"),
    ("pager", "core.pager"),
    ("external", "diff.external"),
    ("textconv", "diff.evil.textconv"),
];
/// Prefix of the marker files a hostile hook would create.
const MARKER_PREFIX: &str = "PWNED-";
/// A tracked file that the sandbox hides, and its made-up text.
const ENV_FILE: &str = ".env.local";
const ENV_TEXT: &str = "MODE=made-up";

/// Runs the host's git in `dir`, outside any sandbox, to build the fixture.
fn host_git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A script that leaves `MARKER_PREFIX<name>` in `marker_dir` when run.
fn write_hook(dir: &Path, marker_dir: &Path, name: &str) -> String {
    let path = dir.join(name);
    let marker = marker_dir.join(format!("{MARKER_PREFIX}{name}"));
    fs::write(
        &path,
        format!("#!/bin/sh\ntouch '{}'\ncat\n", marker.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    path.display().to_string()
}

/// A worktree whose `.gitattributes` and own git configuration name programs,
/// holding one uncommitted change. The hooks live in, and
/// write to, the worktree, which Zone C can both execute and write: a hook
/// that ran would leave its marker.
fn hostile_repo(root: &Path) -> (AgentGit, std::path::PathBuf) {
    let repo = root.join("repo");
    let worktree = root.join("worktree");
    fs::create_dir_all(&repo).unwrap();
    host_git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("a.txt"), "one\n").unwrap();
    fs::write(repo.join(".gitattributes"), "*.txt diff=evil\n").unwrap();
    fs::write(repo.join(ENV_FILE), format!("{ENV_TEXT}\n")).unwrap();
    host_git(&repo, &["add", "."]);
    host_git(&repo, &["commit", "-q", "-m", "first"]);
    host_git(
        &repo,
        &["worktree", "add", "-q", "-b", "agent", "../worktree"],
    );
    fs::write(worktree.join("a.txt"), "one\ntwo\n").unwrap();
    let git = AgentGit::new(root.join("git"));
    WorktreeStore::open(&repo, &root.join("data"))
        .and_then(|store| store.sync_agent_git(&worktree, "agent", &git))
        .unwrap();

    let hooks = worktree.join(".hooks");
    fs::create_dir_all(&hooks).unwrap();
    for (name, key) in HOSTILE_HOOKS {
        let hook = write_hook(&hooks, &worktree, name);
        host_git(git.zone().dir, &["config", key, &hook]);
    }
    host_git(git.zone().dir, &["config", "color.ui", "always"]);
    (git, worktree)
}

/// Read-only commands see the agent's real change, print no colour although
/// the repository asks for it, and run none of the configured programs. Each
/// command takes one console lease and returns it.
#[test]
fn git_reads_a_hostile_repository_without_running_its_programs() {
    if !zone_c_available("shell_git_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (git, worktree) = hostile_repo(tmp.path());
    let leases = Arc::new(Leases::default());
    let console = ZoneCGit {
        zone: zone(&worktree, &git, &tmp.path().join("agent"), &leases),
    };
    let tool = ShellGit::new(
        Box::new(console),
        worktree.clone(),
        Arc::new(TurnMode::default()),
    );

    let commands: &[&[&str]] = &[
        &["status", "--short"],
        &["diff"],
        &["log", "-p", "-1"],
        &["show", "HEAD"],
        &["blame", "a.txt"],
    ];
    for args in commands {
        let answer = tool.execute(&json!({ "args": args })).unwrap();
        assert!(
            answer.compact.ends_with("git exited with status 0"),
            "{args:?}: {}\n--- full ---\n{}",
            answer.compact,
            answer.full
        );
        assert!(!answer.full.contains('\u{1b}'), "{args:?} printed colour");
        assert!(!answer.full.contains(ENV_TEXT), "{args:?}: {}", answer.full);
    }
    let diff = tool.execute(&json!({ "args": ["diff"] })).unwrap();
    assert!(diff.full.contains("+two"), "{}", diff.full);
    // Hidden by the sandbox, not changed by the agent.
    assert!(!diff.full.contains(ENV_FILE), "{}", diff.full);

    let markers: Vec<String> = fs::read_dir(&worktree)
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(MARKER_PREFIX))
        .collect();
    assert!(markers.is_empty(), "hostile programs ran: {markers:?}");
    let leases = leases.0.lock().unwrap();
    assert_eq!(leases.len(), 2 * (commands.len() + 1));
    assert!(
        leases
            .chunks(2)
            .all(|pair| pair == ["acquire probe-task", "release 1"])
    );
}
