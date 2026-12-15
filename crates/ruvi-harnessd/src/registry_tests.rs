//! Tests for canonical `RepoCollective` identity and N:N `Task <-> Repository`
//! enforcement.

use std::path::Path;
use std::process::Command;

use crate::worktrees::WorktreeStore;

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

fn init_repo(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(dir.join("README.md"), "repo\n").unwrap();
    run_git(dir, &["add", "README.md"]);
    run_git(dir, &["commit", "--quiet", "-m", "init"]);
    dir.canonicalize().unwrap()
}

#[test]
fn many_to_many_tasks_share_repo_collective_across_worktrees_and_isolate_same_names() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_a = init_repo(&tmp.path().join("group-1/app"));
    let repo_b = init_repo(&tmp.path().join("group-2/app"));
    let data = tmp.path().join("data");

    let store_a = WorktreeStore::open(&repo_a, &data).unwrap();
    let wt_a1 = store_a.create("claude").unwrap();

    let mut reg = TaskRepoRegistry::new();
    reg.create_task("task-1", "Span both repos").unwrap();
    reg.create_task("task-2", "Independent work on repo_a")
        .unwrap();

    // Task 1 attaches both repo_a (via worktree) and repo_b (same directory name,
    // distinct repo_id).
    let (first_att, first_shared) = reg
        .attach_repo(
            "task-1",
            &wt_a1.path,
            Some((wt_a1.id.clone(), wt_a1.path.clone())),
        )
        .unwrap();
    let (second_att, second_shared) = reg.attach_repo("task-1", &repo_b, None).unwrap();
    assert!(!first_shared);
    assert!(!second_shared);
    assert_ne!(first_att.repo_id, second_att.repo_id);
    assert_eq!(reg.get_task("task-1").unwrap().attached_repos.len(), 2);

    // Task 2 attaches repo_a via main checkout path: resolves to identical repo_id.
    let (shared_att, is_shared_now) = reg.attach_repo("task-2", &repo_a, None).unwrap();
    assert!(is_shared_now);
    assert_eq!(shared_att.repo_id, first_att.repo_id);

    let shared = reg.shared_repos();
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0].identity.repo_id, first_att.repo_id);
    assert!(shared[0].is_shared());
    assert_eq!(reg.tasks_for_repo(&first_att.repo_id).len(), 2);

    // Detaching task-1 drops sharing; detaching task-2 removes collective entry.
    reg.detach_repo("task-1", &first_att.repo_id).unwrap();
    assert_eq!(reg.shared_repos(), [] as [&RepoCollectiveEntry; 0]);
    assert!(!reg.repo_collective(&first_att.repo_id).unwrap().is_shared());

    reg.detach_repo("task-2", &first_att.repo_id).unwrap();
    assert!(reg.repo_collective(&first_att.repo_id).is_none());
}

#[test]
fn authorize_path_allows_attached_worktree_and_rejects_unattached_or_escapes() {
    let tmp = tempfile::tempdir().unwrap();
    let attached = init_repo(&tmp.path().join("attached"));
    let unattached = init_repo(&tmp.path().join("unattached"));
    let outside = tmp.path().join("outside-secret.txt");
    std::fs::write(&outside, "secret").unwrap();
    let data = tmp.path().join("data");

    let store = WorktreeStore::open(&attached, &data).unwrap();
    let wt = store.create("claude").unwrap();
    std::fs::write(wt.path.join("work.rs"), "pub fn x() {}\n").unwrap();

    let mut reg = TaskRepoRegistry::new();
    reg.create_task("task-safe", "Edit attached worktree")
        .unwrap();
    reg.attach_repo(
        "task-safe",
        &attached,
        Some((wt.id.clone(), wt.path.clone())),
    )
    .unwrap();

    // Allowed inside assigned worktree.
    let ok = reg
        .authorize_path("task-safe", &wt.path.join("work.rs"))
        .unwrap();
    assert_eq!(ok.worktree_id.as_deref(), Some(wt.id.as_str()));

    // Unattached repository must be denied without discovery.
    assert!(matches!(
        reg.authorize_path("task-safe", &unattached.join("README.md")),
        Err(RegistryError::UnattachedRepo { .. })
    ));

    // Relative escape out of attached root must fail closed.
    assert!(matches!(
        reg.authorize_path("task-safe", Path::new("../unattached/README.md")),
        Err(RegistryError::PathEscape(_))
    ));

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, wt.path.join("escape_link")).unwrap();
        assert!(matches!(
            reg.authorize_path("task-safe", &wt.path.join("escape_link")),
            Err(RegistryError::PathEscape(_))
        ));

        // Simulate macOS `/var -> /private/var`: access through a symlinked ancestor directory.
        let alias_data = tmp.path().join("data-alias");
        std::os::unix::fs::symlink(&data, &alias_data).unwrap();
        let rel_wt = wt.path.strip_prefix(&data).unwrap();
        let aliased_escape = alias_data.join(rel_wt).join("escape_link");
        assert!(matches!(
            reg.authorize_path("task-safe", &aliased_escape),
            Err(RegistryError::PathEscape(_))
        ));
    }
}
