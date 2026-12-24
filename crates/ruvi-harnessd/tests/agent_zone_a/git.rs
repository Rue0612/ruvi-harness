//! The git directory an agent sees, end to end: its own version and
//! checkpoints, and nothing else of the repository.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use super::{Fixture, call, start_agent};

/// Prompt that makes the fake driver report what git shows it.
pub const GIT_PROMPT: &str = "look at git";
/// The file added to the agent's worktree. `git status` also lists the empty
/// files that the sandbox mounts over absent settings.
const WORK_FILE: &str = "work.txt";
/// Names the repository's shared git directory, which Zone A must hide.
pub const SHARED_GIT_ENV: &str = "RUVI_AGENT_TEST_SHARED_GIT";

/// Runs the host's git in `dir`.
pub fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// What the fake driver answers to [`GIT_PROMPT`].
pub fn look() -> String {
    // The shim adds a line of its own, so only the expected ones count.
    let count = |args: &[&str], start: &str| {
        let out = Command::new("git").args(args).output();
        out.map_or_else(
            |err| format!("error {err}"),
            |out| {
                let text = String::from_utf8_lossy(&out.stdout);
                let lines = text.lines().filter(|line| line.starts_with(start));
                lines.count().to_string()
            },
        )
    };
    let shared = std::env::var_os(SHARED_GIT_ENV).map(PathBuf::from).unwrap();
    let link = std::fs::read_to_string(".git").unwrap_or_default();
    let own = Path::new(link.trim().trim_start_matches("gitdir: "));
    format!(
        "commits={} changes={} shared={} own={} write={}",
        count(&["log", "--all", "--format=commit %H"], "commit "),
        count(&["status", "--short"], &format!("?? {WORK_FILE}")),
        shared.join("HEAD").exists(),
        own.join("HEAD").exists(),
        std::fs::write(own.join("HEAD"), "x").is_ok(),
    )
}

/// The agent starts with one commit, sees its own checkpoint on the next
/// turn, and never another agent's work or the shared git directory.
pub fn the_agent_reads_only_its_own_git(fx: &Fixture) {
    std::fs::write(fx.repo.join("README.md"), "hi again\n").unwrap();
    git(&fx.repo, &["commit", "-qam", "second"]);
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let ids = [start_agent(&sup, fx), start_agent(&sup, fx)];
    let on = |id: &str| json!({ "repoPath": fx.repo, "id": id });
    let look = |id: &str| {
        let mut params = on(id);
        params["prompt"] = json!(GIT_PROMPT);
        let turn = call(&sup, "agent/prompt", &params).unwrap();
        turn["text"].as_str().unwrap().to_owned()
    };
    let seen = |commits, changes| {
        format!("commits={commits} changes={changes} shared=false own=true write=false")
    };
    let agent = &ids[0];
    let worktree = call(&sup, "worktree/get", &on(agent)).unwrap();
    let path = PathBuf::from(worktree["worktree"]["path"].as_str().unwrap());
    std::fs::write(path.join(WORK_FILE), "work\n").unwrap();
    assert_eq!(look(agent), seen(1, 1));
    call(&sup, "worktree/checkpoint", &on(agent)).unwrap();
    assert_eq!(look(agent), seen(2, 0));
    assert_eq!(look(&ids[1]), seen(1, 0));
    for id in &ids {
        call(&sup, "agent/stop", &on(id)).unwrap();
    }
    println!("test the_agent_reads_only_its_own_git ... ok");
}
