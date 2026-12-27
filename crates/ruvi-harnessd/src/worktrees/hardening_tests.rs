//! ADR 0008 worktree hardening tests: PID crash locks, `.worktreeinclude`
//! confinement and rules, and finished-worktree retention caps.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use super::include::{MAX_WORKTREEINCLUDE_BYTES, copy_worktree_includes};
use super::*;

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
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

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
    data: PathBuf,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&repo).unwrap();
    run_git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("tracked.txt"), "base\n").unwrap();
    run_git(&repo, &["add", "tracked.txt"]);
    run_git(&repo, &["commit", "--quiet", "-m", "init"]);
    let repo = repo.canonicalize().unwrap();
    Fixture { tmp, repo, data }
}

#[test]
fn crash_locks_protect_from_remove_and_unlock_only_dead_daemon_pids() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let dead_wt = store.create("claude").unwrap();
    let live_wt = store.create("claude").unwrap();
    let manual_wt = store.create("claude").unwrap();

    store.lock_for_pid(&dead_wt.id, 999_001).unwrap();
    store.lock_for_pid(&live_wt.id, std::process::id()).unwrap();
    // Manual lock without the daemon prefix must stay locked.
    run_git(
        &f.repo,
        &[
            "worktree",
            "lock",
            "--reason",
            "manual-hold",
            "--",
            manual_wt.path.to_str().unwrap(),
        ],
    );

    assert_eq!(
        store.get(&dead_wt.id).unwrap().locked_reason.as_deref(),
        Some("ruvi-harness:pid:999001")
    );

    // Both regular and discard removal must refuse a locked worktree.
    assert!(matches!(
        store.remove(&dead_wt.id, false),
        Err(WorktreeError::Locked { .. })
    ));
    assert!(matches!(
        store.remove(&dead_wt.id, true),
        Err(WorktreeError::Locked { .. })
    ));

    let unlocked = store.unlock_stale_locks_with(|pid| pid != 999_001).unwrap();
    assert_eq!(unlocked, vec![dead_wt.id.clone()]);
    assert!(store.get(&dead_wt.id).unwrap().locked_reason.is_none());
    assert!(store.get(&live_wt.id).unwrap().locked_reason.is_some());
    assert_eq!(
        store.get(&manual_wt.id).unwrap().locked_reason.as_deref(),
        Some("manual-hold")
    );

    store.unlock(&live_wt.id).unwrap();
    store.unlock(&manual_wt.id).unwrap();
    store.remove(&dead_wt.id, false).unwrap();
    store.remove(&live_wt.id, false).unwrap();
    store.remove(&manual_wt.id, false).unwrap();
}

#[cfg(unix)]
#[test]
fn real_dead_child_pid_is_detected_and_unlocked() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();

    let mut child = Command::new("true").spawn().unwrap();
    let dead_pid = child.id();
    let _ = child.wait().unwrap();

    assert!(is_pid_alive(std::process::id()));
    assert!(!is_pid_alive(dead_pid));

    store.lock_for_pid(&wt.id, dead_pid).unwrap();
    assert_eq!(store.unlock_stale_locks().unwrap(), vec![wt.id.clone()]);
    assert!(store.get(&wt.id).unwrap().locked_reason.is_none());
}

#[test]
fn worktreeinclude_copies_matching_ignored_files_and_skips_unmatched() {
    let f = fixture();
    std::fs::write(
        f.repo.join(".gitignore"),
        ".env\n.env.*\nsecrets/\nignored-only.txt\n",
    )
    .unwrap();
    std::fs::write(
        f.repo.join(WORKTREE_INCLUDE_FILE),
        "# Copy env & non-public secrets\n.env*\n!.env.skip\nsecrets/\n!secrets/skip.txt\ntracked.txt\n",
    )
    .unwrap();
    run_git(&f.repo, &["add", ".gitignore", WORKTREE_INCLUDE_FILE]);
    run_git(&f.repo, &["commit", "--quiet", "-m", "add ignore rules"]);

    std::fs::create_dir_all(f.repo.join("secrets/nested")).unwrap();
    std::fs::write(f.repo.join(".env"), "LOCAL=1\n").unwrap();
    std::fs::write(f.repo.join(".env.skip"), "NOPE\n").unwrap();
    std::fs::write(f.repo.join("secrets/key.txt"), "secret\n").unwrap();
    std::fs::write(f.repo.join("secrets/nested/sub.txt"), "sub\n").unwrap();
    std::fs::write(f.repo.join("secrets/skip.txt"), "skip\n").unwrap();
    std::fs::write(f.repo.join("ignored-only.txt"), "unmatched\n").unwrap();

    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();

    assert_eq!(
        std::fs::read_to_string(wt.path.join(".env")).unwrap(),
        "LOCAL=1\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt.path.join("secrets/key.txt")).unwrap(),
        "secret\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt.path.join("secrets/nested/sub.txt")).unwrap(),
        "sub\n"
    );
    assert!(!wt.path.join(".env.skip").exists());
    assert!(!wt.path.join("secrets/skip.txt").exists());
    assert!(!wt.path.join("ignored-only.txt").exists());
    assert_eq!(
        std::fs::read_to_string(wt.path.join("tracked.txt")).unwrap(),
        "base\n"
    );
}

#[cfg(unix)]
#[test]
fn worktreeinclude_rejects_symlinks_and_enforces_byte_budget() {
    use std::os::unix::fs::symlink;

    let f = fixture();
    let outside = f.tmp.path().join("outside-secret.txt");
    std::fs::write(&outside, "host secret\n").unwrap();

    std::fs::write(f.repo.join(".gitignore"), ".env\nsecret-link\nbig.bin\n").unwrap();
    std::fs::write(
        f.repo.join(WORKTREE_INCLUDE_FILE),
        ".env\nsecret-link\n../outside-secret.txt\n.git/config\nbig.bin\n",
    )
    .unwrap();
    run_git(&f.repo, &["add", ".gitignore", WORKTREE_INCLUDE_FILE]);
    run_git(&f.repo, &["commit", "--quiet", "-m", "rules"]);

    symlink(&outside, f.repo.join("secret-link")).unwrap();
    std::fs::write(f.repo.join(".env"), "SAFE=1\n").unwrap();
    // Pre-write a large file sized just over MAX_WORKTREEINCLUDE_BYTES? Instead
    // test cap using an existing sparse file so disk usage stays ~0 bytes.
    let big = std::fs::File::create(f.repo.join("big.bin")).unwrap();
    big.set_len(MAX_WORKTREEINCLUDE_BYTES + 1).unwrap();

    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();

    assert!(wt.path.join(".env").exists());
    assert!(!wt.path.join("secret-link").exists());
    assert!(!wt.path.join("big.bin").exists());

    // Calling directly reports skipped matches accurately.
    std::fs::remove_file(wt.path.join(".env")).unwrap();
    let report = copy_worktree_includes(&f.repo, &wt.path, &Git::in_dir(&f.repo)).unwrap();
    assert_eq!(report.copied, vec![PathBuf::from(".env")]);
    assert!(report.skipped.contains(&PathBuf::from("secret-link")));
    assert!(report.skipped.contains(&PathBuf::from("big.bin")));
}

#[test]
fn an_agents_lock_ends_with_it_and_the_users_stays() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let id = store.create("claude").unwrap().id;
    let reason = || store.get(&id).unwrap().locked_reason;

    let ours = format_pid_lock_reason(std::process::id());
    let lock = store.lock_for_agent(&id).unwrap();
    assert_eq!(reason(), Some(ours));
    drop(lock);
    assert_eq!(reason(), None);

    // The number of a daemon that died, which another program has now.
    let mut other = Command::new("sleep").arg("60").spawn().unwrap();
    store.lock_for_pid(&id, other.id()).unwrap();
    let taken = store.lock_for_agent(&id);
    other.kill().unwrap();
    other.wait().unwrap();
    if cfg!(target_os = "linux") {
        assert!(taken.unwrap().is_some());
        assert_eq!(reason(), None);
    } else {
        // Elsewhere the program's name is not known, so the lock stays.
        assert!(matches!(taken, Err(WorktreeError::Locked { .. })));
        store.unlock(&id).unwrap();
    }

    let path = store.get(&id).unwrap().path;
    let lock = ["worktree", "lock", "--", path.to_str().unwrap()];
    run_git(&f.repo, &lock);
    assert!(store.lock_for_agent(&id).unwrap().is_none());
    assert_eq!(reason().as_deref(), Some(""));
}

/// The computer went off with the agent running, and its worktree was deleted.
#[test]
fn a_locked_worktree_that_is_gone_is_made_again() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let made = store.create("claude").unwrap();
    store.lock_for_pid(&made.id, std::process::id()).unwrap();
    std::fs::remove_dir_all(&made.path).unwrap();

    store.unlock_left(&made.id).unwrap();
    let (again, remade) = store
        .get_or_remake(&made.id, || Ok("HEAD".to_owned()))
        .unwrap();
    assert!(remade);
    assert!(again.path.join("tracked.txt").exists());
}

#[test]
fn retention_prunes_oldest_finished_while_protecting_dirty_unmerged_and_locked() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();

    let finished_1 = store.create("claude").unwrap();
    thread::sleep(Duration::from_millis(20));
    let finished_2 = store.create("claude").unwrap();
    thread::sleep(Duration::from_millis(20));
    let finished_3 = store.create("claude").unwrap();

    let dirty = store.create("claude").unwrap();
    std::fs::write(dirty.path.join("tracked.txt"), "dirty\n").unwrap();

    let unmerged = store.create("claude").unwrap();
    std::fs::write(unmerged.path.join("feature.txt"), "work\n").unwrap();
    run_git(&unmerged.path, &["add", "feature.txt"]);
    run_git(&unmerged.path, &["commit", "--quiet", "-m", "unmerged"]);

    let locked = store.create("claude").unwrap();
    store.lock_for_pid(&locked.id, std::process::id()).unwrap();

    let removed = store
        .prune_finished(RetentionPolicy {
            max_finished_worktrees: 1,
        })
        .unwrap();
    let removed_ids: Vec<_> = removed.iter().map(|r| r.worktree.id.as_str()).collect();
    assert_eq!(
        removed_ids,
        [finished_1.id.as_str(), finished_2.id.as_str()]
    );

    let remaining: Vec<_> = store.list().unwrap().into_iter().map(|w| w.id).collect();
    assert!(remaining.contains(&finished_3.id));
    assert!(remaining.contains(&dirty.id));
    assert!(remaining.contains(&unmerged.id));
    assert!(remaining.contains(&locked.id));
    assert!(!remaining.contains(&finished_1.id));
    assert!(!remaining.contains(&finished_2.id));

    store.unlock(&locked.id).unwrap();
}

#[test]
fn worktreeinclude_fails_closed_when_file_or_rules_exceed_limits() {
    use std::fmt::Write as _;

    use super::include::{MAX_WORKTREEINCLUDE_FILE_BYTES, MAX_WORKTREEINCLUDE_RULES};

    let f = fixture();
    std::fs::write(f.repo.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(f.repo.join(".env"), "SECRET=1\n").unwrap();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let wt = store.create("claude").unwrap();

    // Oversized .worktreeinclude (> 64 KiB) fails closed and copies nothing.
    let mut oversized = String::from(".env\n");
    while (oversized.len() as u64) <= MAX_WORKTREEINCLUDE_FILE_BYTES {
        oversized.push_str("# pad line to exceed max bytes\n");
    }
    std::fs::write(f.repo.join(".worktreeinclude"), &oversized).unwrap();
    let report = copy_worktree_includes(&f.repo, &wt.path, &Git::in_dir(&f.repo)).unwrap();
    assert_eq!(report.copied, Vec::<PathBuf>::new());
    assert_eq!(report.skipped, vec![PathBuf::from(".worktreeinclude")]);

    // Too many rules (> MAX_WORKTREEINCLUDE_RULES) also fails closed.
    let mut too_many = String::new();
    for idx in 0..=MAX_WORKTREEINCLUDE_RULES {
        writeln!(too_many, "file-{idx}.txt").unwrap();
    }
    std::fs::write(f.repo.join(".worktreeinclude"), &too_many).unwrap();
    let report = copy_worktree_includes(&f.repo, &wt.path, &Git::in_dir(&f.repo)).unwrap();
    assert_eq!(report.copied, Vec::<PathBuf>::new());
    assert_eq!(report.skipped, vec![PathBuf::from(".worktreeinclude")]);
}

/// Looking at the worktrees never breaks one that is being made: its record
/// starts as an empty directory, which a prune would remove.
#[test]
fn a_look_leaves_the_record_of_a_worktree_being_made() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let agent = store.create("claude").unwrap();
    let making = f.repo.join(".git/worktrees/claude-2");
    std::fs::create_dir(&making).unwrap();
    store.list().unwrap();
    store.lock_for_agent(&agent.id).unwrap();
    assert!(making.exists());
}
