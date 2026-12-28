//! Tests for agent worktrees: pure helpers, then real git repositories in
//! temporary directories (create, list, checkpoint, the no-lost-work guards
//! of remove, and that git never trusts what an agent wrote).

use std::path::{Path, PathBuf};
use std::process::Command;

use super::porcelain::{agent_worktrees, parse_porcelain};
use super::*;

pub(super) fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        // Newer versions of git go on with it after the command, and its lock
        // would come and go during a test.
        .args(["-c", "maintenance.auto=false"])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Every `ruvi/agent/*` branch, one per line.
pub(super) fn agent_refs(repo: &Path) -> String {
    run_git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/ruvi/agent/",
        ],
    )
}

/// A repository with one commit, plus a separate data directory.
pub(super) struct Fixture {
    _tmp: tempfile::TempDir,
    pub(super) repo: PathBuf,
    pub(super) data: PathBuf,
}

impl Fixture {
    /// The repository with the agents' work.
    pub(super) fn own(&self) -> PathBuf {
        own::own_dir(&self.data, &self.repo)
    }
}

pub(super) fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    // Canonical paths, so they compare equal to what git reports (the
    // temporary folder of macOS is behind a symlink).
    let root = tmp.path().canonicalize().unwrap();
    let repo = root.join("project");
    let data = root.join("data");
    std::fs::create_dir_all(&repo).unwrap();
    run_git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    run_git(&repo, &["add", "a.txt"]);
    run_git(&repo, &["commit", "--quiet", "-m", "init"]);
    Fixture {
        _tmp: tmp,
        repo,
        data,
    }
}

#[test]
fn agent_names_are_safe_for_branches_and_paths() {
    for ok in ["claude", "codex-2", "a", &"x".repeat(MAX_AGENT_NAME_LEN)] {
        assert!(validate_agent_name(ok).is_ok(), "{ok}");
    }
    let too_long = "x".repeat(MAX_AGENT_NAME_LEN + 1);
    for bad in ["", "-x", "Claude", "a/b", "a..b", "a b", "../x", &too_long] {
        assert!(validate_agent_name(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn next_id_takes_the_smallest_free_number() {
    assert_eq!(next_id("claude", &[]), "claude-1");
    let taken = ["claude-1".to_owned(), "claude-3".to_owned()];
    assert_eq!(next_id("claude", &taken), "claude-2");
}

#[test]
fn project_key_keeps_name_and_separates_same_named_projects() {
    let a = project_key(Path::new("/home/rue/a/ruvi"));
    let b = project_key(Path::new("/home/rue/b/ruvi"));
    assert!(a.starts_with("ruvi-"), "{a}");
    assert_ne!(a, b, "same name, different paths");
    assert_eq!(a, project_key(Path::new("/home/rue/a/ruvi")), "stable");
}

/// Keys that fit stay as they are: worktrees and chats on disk are found by
/// them.
#[test]
fn a_project_key_is_never_too_long_to_name_a_directory() {
    let key = |len: usize| project_key(&Path::new("/p").join("n".repeat(len)));
    assert!(
        key(MAX_PROJECT_KEY_NAME).starts_with(&format!("{}-", "n".repeat(MAX_PROJECT_KEY_NAME)))
    );
    assert_eq!(key(MAX_PROJECT_KEY_NAME).len(), MAX_FILE_NAME_BYTES);
    assert_eq!(key(MAX_FILE_NAME_BYTES).len(), MAX_FILE_NAME_BYTES);
}

#[test]
fn porcelain_keeps_only_agent_branches_and_parses_locks() {
    let text = "worktree /p\nHEAD 1\nbranch refs/heads/main\n\n\
                worktree /w/claude-1\nHEAD 2\nbranch refs/heads/ruvi/agent/claude-1\nlocked ruvi-harness: an agent works here\n\n\
                worktree /w/claude-2\nHEAD 5\nbranch refs/heads/ruvi/agent/claude-2\nlocked\n\n\
                worktree /w/gone-1\nHEAD 3\nbranch refs/heads/ruvi/agent/gone-1\nprunable gitdir file points to non-existent location\n\n\
                worktree /d\nHEAD 4\ndetached\n";
    let list = agent_worktrees(parse_porcelain(text));
    assert_eq!(
        list,
        [
            AgentWorktree {
                id: "claude-1".into(),
                path: "/w/claude-1".into(),
                branch: "ruvi/agent/claude-1".into(),
                missing: false,
                locked_reason: Some("ruvi-harness: an agent works here".into()),
            },
            AgentWorktree {
                id: "claude-2".into(),
                path: "/w/claude-2".into(),
                branch: "ruvi/agent/claude-2".into(),
                missing: false,
                locked_reason: Some(String::new()),
            },
            AgentWorktree {
                id: "gone-1".into(),
                path: "/w/gone-1".into(),
                branch: "ruvi/agent/gone-1".into(),
                missing: true,
                locked_reason: None,
            },
        ]
    );
}

#[test]
fn create_makes_a_branch_and_a_worktree_outside_the_project() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    assert_eq!(store.repo_root(), f.repo);

    let first = store.create("claude").unwrap();
    let second = store.create("claude").unwrap();
    assert_eq!(
        (first.id.as_str(), second.id.as_str()),
        ("claude-1", "claude-2")
    );
    assert_eq!(first.branch, "ruvi/agent/claude-1");
    assert!(first.path.starts_with(f.data.join(WORKTREES_DIR)));
    assert!(!first.path.starts_with(&f.repo), "outside the project");
    assert_eq!(
        std::fs::read_to_string(first.path.join("a.txt")).unwrap(),
        "one\n"
    );

    let ids: Vec<_> = store.list().unwrap().into_iter().map(|w| w.id).collect();
    assert_eq!(ids, ["claude-1", "claude-2"]);
    // The user's checkout is untouched.
    assert_eq!(run_git(&f.repo, &["branch", "--show-current"]), "main");
}

#[test]
fn opening_from_an_agent_worktree_finds_the_same_store() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    let inner = WorktreeStore::open(&wt.path, &f.data).unwrap();
    assert_eq!(inner.repo_root(), store.repo_root());
    assert_eq!(inner.base(), store.base());
}

#[test]
fn create_rejects_bad_names_and_non_repos() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    assert!(matches!(
        store.create("../evil"),
        Err(WorktreeError::InvalidName(_))
    ));
    let not_repo = tempfile::tempdir().unwrap();
    assert!(matches!(
        WorktreeStore::open(not_repo.path(), &f.data),
        Err(WorktreeError::NotARepo(_))
    ));
}

#[test]
fn remove_refuses_to_lose_uncommitted_or_unmerged_work() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();

    std::fs::write(wt.path.join("a.txt"), "changed\n").unwrap();
    assert!(matches!(
        store.remove("claude-1", false),
        Err(WorktreeError::Dirty(_))
    ));

    run_git(&wt.path, &["commit", "--quiet", "-am", "agent work"]);
    assert!(matches!(
        store.remove("claude-1", false),
        Err(WorktreeError::Unmerged(_))
    ));
    assert!(wt.path.exists(), "nothing removed after a refusal");

    let removed = store.remove("claude-1", true).unwrap();
    assert!(removed.branch_kept.is_none(), "{:?}", removed.branch_kept);
    assert!(!wt.path.exists());
    assert_eq!(store.list().unwrap(), [] as [_; 0]);
    assert_eq!(agent_refs(&f.own()), "");
}

#[test]
fn remove_of_a_merged_clean_worktree_needs_no_discard() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    store.remove(&wt.id, false).unwrap();
    assert!(!wt.path.exists());
    assert!(matches!(
        store.remove(&wt.id, false),
        Err(WorktreeError::NotFound(_))
    ));
}

#[test]
fn a_worktree_deleted_by_hand_is_listed_as_missing_then_cleaned() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    std::fs::remove_dir_all(&wt.path).unwrap();
    // The branch (and any work on it) stays, listed as missing.
    let list = store.list().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].missing && list[0].id == "claude-1");
    // The branch name stays taken, so a new worktree never reuses it.
    assert_eq!(store.create("claude").unwrap().id, "claude-2");
    // Removing it deletes just the branch.
    store.remove("claude-1", false).unwrap();
    assert_eq!(agent_refs(&f.own()), "ruvi/agent/claude-2");
}

/// A `core.fsmonitor` program in the repository's config (a plugin with
/// `project-write` can plant one) must not run when the harness runs git.
#[cfg(unix)]
#[test]
fn git_never_runs_a_planted_fsmonitor_program() {
    use std::os::unix::fs::PermissionsExt;

    let f = fixture();
    let marker = f.repo.parent().unwrap().join("fsmonitor-ran");
    let script = f.repo.parent().unwrap().join("fsmonitor.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    run_git(
        &f.repo,
        &["config", "core.fsmonitor", script.to_str().unwrap()],
    );
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    // `remove` runs `git status` in the worktree, which shares the config.
    store.remove(&wt.id, false).unwrap();
    assert!(!marker.exists(), "git ran the planted fsmonitor program");
}

fn identity() -> Identity {
    Identity {
        name: "Harness".into(),
        email: "harness@example.invalid".into(),
    }
}

#[test]
fn checkpoint_commits_every_change_on_the_agent_branch_only() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    assert_eq!(
        store.checkpoint(&wt.id, "nothing", &identity()).unwrap(),
        None,
        "a clean worktree makes no commit"
    );

    std::fs::write(wt.path.join("a.txt"), "changed\n").unwrap();
    std::fs::write(wt.path.join("new.txt"), "new\n").unwrap();
    let commit = store.checkpoint(&wt.id, "step 1", &identity()).unwrap();
    assert!(commit.is_some());
    let log = run_git(&wt.path, &["log", "-1", "--format=%an <%ae>|%cn|%s"]);
    assert_eq!(log, "Harness <harness@example.invalid>|Harness|step 1");
    assert_eq!(
        run_git(&wt.path, &["status", "--porcelain"]),
        "",
        "all committed"
    );
    // The user's branch did not move.
    assert_eq!(run_git(&f.repo, &["log", "-1", "--format=%s"]), "init");
    // Committed work counts as unmerged, so remove still protects it.
    assert!(matches!(
        store.remove(&wt.id, false),
        Err(WorktreeError::Unmerged(_))
    ));
}

#[test]
fn checkpoint_of_a_gone_worktree_fails() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    std::fs::remove_dir_all(&wt.path).unwrap();
    assert!(matches!(
        store.checkpoint(&wt.id, "x", &identity()),
        Err(WorktreeError::Gone(_))
    ));
}

/// The agent can rewrite the `.git` file of its worktree. The harness must
/// still commit into the real repository, never into one the agent points
/// it to (whose config could make git run the agent's programs).
#[test]
fn checkpoint_ignores_a_rewritten_dot_git_file() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    let fake = f.repo.parent().unwrap().join("fake");
    run_git(
        f.repo.parent().unwrap(),
        &["init", "--quiet", fake.to_str().unwrap()],
    );
    std::fs::write(
        wt.path.join(".git"),
        format!("gitdir: {}\n", fake.join(".git").display()),
    )
    .unwrap();
    std::fs::write(wt.path.join("work.txt"), "agent work\n").unwrap();

    store.checkpoint(&wt.id, "real", &identity()).unwrap();
    let subject = run_git(
        &f.own(),
        &["log", "-1", "--format=%s", "ruvi/agent/claude-1"],
    );
    assert_eq!(subject, "real", "committed on the real agent branch");
    let fake_log = Command::new("git")
        .arg("-C")
        .arg(&fake)
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .output()
        .unwrap();
    assert!(
        !fake_log.status.success(),
        "nothing committed in the fake repository"
    );
}

#[test]
fn git_dir_of_comes_from_the_repository_records() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    let git_dir = store.git_dir_of(&wt).unwrap();
    assert!(
        git_dir.starts_with(store.common_dir().canonicalize().unwrap())
            || git_dir.starts_with(store.common_dir()),
        "{}",
        git_dir.display()
    );
}

/// Creates the empty mode-0444 mount points bubblewrap leaves on the host.
#[cfg(unix)]
fn plant_placeholders(worktree: &Path) {
    use std::os::unix::fs::PermissionsExt;
    for name in ruvi_harness_sandbox::PROTECTED_WORKTREE_FILES {
        let path = worktree.join(name);
        std::fs::write(&path, "").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn sandbox_placeholders_are_never_committed_or_counted_as_changes() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    plant_placeholders(&wt.path);
    // A repository setting must not hide them from the filter.
    run_git(&f.repo, &["config", "status.showUntrackedFiles", "no"]);
    assert!(!store.is_dirty(&wt).unwrap());
    assert_eq!(
        store.checkpoint(&wt.id, "nothing", &identity()).unwrap(),
        None
    );

    std::fs::write(wt.path.join("new.txt"), "new\n").unwrap();
    store.checkpoint(&wt.id, "step", &identity()).unwrap();
    let files = run_git(&wt.path, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files, "new.txt");
    for name in ruvi_harness_sandbox::PROTECTED_WORKTREE_FILES {
        assert!(wt.path.join(name).exists(), "a live mount point stays");
    }

    // Reading a closed directory leaves them as they are.
    let clean = store.create("claude").unwrap();
    plant_placeholders(&clean.path);
    let closed = clean.path.join("closed");
    std::fs::create_dir(&closed).unwrap();
    std::fs::set_permissions(&closed, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    store.remove(&clean.id, false).unwrap();
}

#[cfg(unix)]
#[test]
fn protected_files_with_real_content_or_writable_are_committed() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();
    // Empty but writable, and read-only but not empty: both are someone's.
    std::fs::write(wt.path.join(".envrc"), "").unwrap();
    std::fs::write(wt.path.join(".mcp.json"), "{}\n").unwrap();
    let mut perms = std::fs::metadata(wt.path.join(".mcp.json"))
        .unwrap()
        .permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(wt.path.join(".mcp.json"), perms).unwrap();

    assert!(store.is_dirty(&wt).unwrap());
    store.checkpoint(&wt.id, "user files", &identity()).unwrap();
    let files = run_git(&wt.path, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files, ".envrc\n.mcp.json");
}

#[cfg(unix)]
#[test]
fn a_broken_file_is_written_by_git_and_never_through_a_link() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let dir = f.data.join("scratch");
    let staging = f.data.join("staging");
    let head = run_git(&f.repo, &["rev-parse", "HEAD"]);
    store.prepare_scratch(&dir, &head, None).unwrap();
    // What a test run could leave behind.
    let outside = f.data.join("outside");
    std::fs::write(&outside, "safe").unwrap();
    std::fs::remove_file(dir.join("a.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("a.txt")).unwrap();

    store
        .write_scratch(&dir, "a.txt", "broken\n", &staging)
        .unwrap();

    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "safe");
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "broken\n"
    );
    assert!(!dir.join("a.txt").is_symlink());

    store.prepare_scratch(&dir, &head, None).unwrap();

    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\n");
}

/// Two goals start their first agents at once.
#[test]
fn agents_made_at_the_same_time_get_their_own_ids() {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, &fx.data).unwrap();
    let ids: std::collections::BTreeSet<String> = std::thread::scope(|scope| {
        let made: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| store.create("claude").unwrap().id))
            .collect();
        made.into_iter().map(|one| one.join().unwrap()).collect()
    });
    assert_eq!(ids.len(), 8);
}
