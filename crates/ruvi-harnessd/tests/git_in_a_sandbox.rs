//! The daemon's Git work inside a sandbox where nothing of the project can be
//! written (decision 0084). This test runs itself again inside it.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::git::NO_GLOBAL_CONFIG;
use ruvi_harnessd::worktrees::scratch::scratch_git;
use ruvi_harnessd::worktrees::{AgentGit, Identity, WorktreeStore};

/// Names the directory of the test, inside the sandbox.
const ROOT_ENV: &str = "RUVI_HARNESS_GIT_TEST_ROOT";
/// Set in the sandbox of a service. There, the daemon wants a closed project.
const SERVICE_DATA_ENV: &str = "RUVI_SERVICE_DATA";
/// The file with the ignore rules of the user's home, which is not there.
const SERVICE_IGNORE_ENV: &str = "RUVI_SERVICE_IGNORE";
/// A text the project had once.
const UNUSED: &str = "work\n";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {error}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn bwrap_works() -> bool {
    let works = Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|status| status.success());
    let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    assert!(works || !in_ci, "bwrap must work in CI");
    works
}

/// Every file of `.git`, with its text.
fn all_files(dot_git: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut dirs = vec![dot_git.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let text = std::fs::read(&path).unwrap();
                files.push((path, text));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn the_life_of_an_agent_fits_in_the_sandbox() {
    if let Some(root) = std::env::var_os(ROOT_ENV) {
        return live(Path::new(&root));
    }
    if !bwrap_works() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (repo, data, theirs) = (root.join("project"), root.join("data"), root.join("theirs"));
    for dir in [&repo, &data] {
        std::fs::create_dir(dir).unwrap();
    }
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "--quiet", "-m", "first"]);
    // The user's other worktree, which the sandbox doesn't show.
    let path = theirs.to_string_lossy();
    git(&repo, &["worktree", "add", "--quiet", "--detach", &path]);
    let dot_git = repo.join(".git");
    let unused = root.join("unused");
    std::fs::write(&unused, UNUSED).unwrap();
    git(&repo, &["hash-object", "-w", &unused.to_string_lossy()]);
    std::fs::write(repo.join("new.txt"), "not committed\n").unwrap();
    std::fs::write(repo.join("private.txt"), "never committed\n").unwrap();
    let rules = root.join("rules");
    std::fs::write(&rules, "private.txt\n").unwrap();
    let before = all_files(&dot_git);

    let mut sandbox = Command::new("bwrap");
    sandbox.args(["--unshare-all", "--die-with-parent", "--ro-bind", "/", "/"]);
    sandbox.args(["--dev", "/dev", "--proc", "/proc"]);
    sandbox.arg("--bind").args([&data, &data]);
    sandbox.arg("--tmpfs").arg(&theirs);
    let out = sandbox
        .arg("--setenv")
        .args([ROOT_ENV.as_ref(), root.as_os_str()])
        .arg("--setenv")
        .args([SERVICE_DATA_ENV.as_ref(), data.as_os_str()])
        .arg("--setenv")
        .args([SERVICE_IGNORE_ENV.as_ref(), rules.as_os_str()])
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "the_life_of_an_agent_fits_in_the_sandbox"])
        .arg("--nocapture")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(out.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");

    assert_eq!(all_files(&dot_git), before);
    assert_eq!(git(&theirs, &["status", "--short"]), "");
    git(&repo, &["fsck", "--strict"]);

    // What is left in the harness's repository needs nothing of the project.
    let store = WorktreeStore::open(&repo, &data).unwrap();
    std::fs::remove_dir_all(dot_git.join("objects")).unwrap();
    std::fs::create_dir(dot_git.join("objects")).unwrap();
    let tip = store.review_range("claude-1").unwrap().tip;
    let own = store.common_dir();
    git(own, &["fsck", "--strict"]);
    let text = |file: &str| git(own, &["show", &format!("{tip}:{file}")]);
    assert_eq!([text("a.txt"), text("new.txt")], ["work", "not committed"]);
}

/// What the daemon does for an agent, from its first file to its end.
fn live(root: &Path) {
    let (repo, data) = (root.join("project"), root.join("data"));
    assert!(std::fs::write(repo.join(".git/config"), "").is_err());
    let store = WorktreeStore::open(&repo, &data).unwrap();
    let identity = Identity {
        name: "t".to_owned(),
        email: "t@example.invalid".to_owned(),
    };
    let start = store.saved_files(&data.join("index"), &identity).unwrap();
    let agent = store.create_at("claude", &start).unwrap();
    assert!(!agent.path.join("private.txt").exists());
    let own = AgentGit::new(data.join("own"));
    store
        .sync_agent_git(&agent.path, &agent.branch, &own)
        .unwrap();
    std::fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    let lock = store.lock_for_agent(&agent.id).unwrap();
    assert!(
        store
            .checkpoint(&agent.id, "m", &identity)
            .unwrap()
            .is_some()
    );
    store
        .sync_agent_git(&agent.path, &agent.branch, &own)
        .unwrap();
    assert_eq!(git(own.zone().dir, &["show", "HEAD:a.txt"]), "work");
    drop(lock);

    let tip = store.tip(&agent.path).unwrap();
    let scratch = data.join("scratch");
    store.prepare_scratch(&scratch, &tip, None).unwrap();
    assert_eq!(
        git(scratch_git(&scratch).zone().dir, &["show", "HEAD:a.txt"]),
        "work"
    );
    store.remove_scratch(&scratch).unwrap();

    // Cleaned, and made again from its branch.
    store.clean(&agent).unwrap();
    assert!(!agent.path.exists());
    let (again, remade) = store.get_or_remake(&agent.id, || store.head()).unwrap();
    assert!(remade);
    assert_eq!(
        std::fs::read_to_string(again.path.join("a.txt")).unwrap(),
        "work\n"
    );

    let removed = store.remove(&agent.id, true).unwrap();
    assert!(removed.branch_kept.is_none());
    assert!(!agent.path.exists());

    // Another one, which stays.
    let start = store.saved_files(&data.join("index"), &identity).unwrap();
    let last = store.create_at("claude", &start).unwrap();
    std::fs::write(last.path.join("a.txt"), UNUSED).unwrap();
    store.checkpoint(&last.id, "m", &identity).unwrap();
}
