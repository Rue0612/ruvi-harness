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

    // Task 1 attaches both repo_a (with a worktree) and repo_b (same directory name,
    // distinct repo_id).
    let (first_att, first_shared) = reg
        .attach_repo(
            "task-1",
            &repo_a,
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
    assert_eq!(shared[0].attached_tasks.len(), 2);

    // Detaching task-1 drops sharing; detaching task-2 removes collective entry.
    reg.detach_repo("task-1", &first_att.repo_id).unwrap();
    assert_eq!(reg.shared_repos(), [] as [&RepoCollectiveEntry; 0]);
    let remaining = reg
        .list_repos()
        .into_iter()
        .find(|entry| entry.identity.repo_id == first_att.repo_id)
        .unwrap();
    assert!(!remaining.is_shared());
    assert_eq!(remaining.attached_tasks.len(), 1);

    reg.detach_repo("task-2", &first_att.repo_id).unwrap();
    assert!(
        reg.list_repos()
            .into_iter()
            .all(|entry| entry.identity.repo_id != first_att.repo_id)
    );
}

/// An id that fits stays as it is: notes and explanations on disk are found
/// by it.
#[test]
fn a_repo_id_is_never_too_long_to_name_a_directory() {
    let id = |len: usize| {
        let root = Path::new("/p").join("n".repeat(len));
        canonical_repo_id(&root, &root.join(DOT_GIT))
    };
    assert!(id(MAX_REPO_ID_NAME).starts_with(&format!("{}-", "n".repeat(MAX_REPO_ID_NAME))));
    assert_eq!(id(MAX_REPO_ID_NAME).len(), MAX_FILE_NAME_BYTES);
    assert_eq!(id(MAX_FILE_NAME_BYTES).len(), MAX_FILE_NAME_BYTES);
}

#[test]
fn project_key_and_canonical_repo_id_match_exact_empty_and_long_name_outputs() {
    use crate::worktrees::project_key;

    let root = Path::new("/");
    assert_eq!(project_key(root), "8a5edab2");
    assert_eq!(
        canonical_repo_id(root, &root.join(DOT_GIT)),
        "b8b6a5d3af0283a6"
    );

    let filtered = Path::new("/p/!!!");
    assert_eq!(project_key(filtered), "5265606b");
    assert_eq!(
        canonical_repo_id(filtered, &filtered.join(DOT_GIT)),
        "5d9d8117aae53201"
    );

    let long = Path::new("/p").join("n".repeat(300));
    let expected_project_key = format!("{}-9db66e2b", "n".repeat(246));
    let expected_repo_id = format!("{}-1435ce114f88cedc", "n".repeat(MAX_REPO_ID_NAME));
    assert_eq!(project_key(&long), expected_project_key);
    assert_eq!(project_key(&long).len(), MAX_FILE_NAME_BYTES);
    assert_eq!(
        canonical_repo_id(&long, &long.join(DOT_GIT)),
        expected_repo_id
    );
    assert_eq!(
        canonical_repo_id(&long, &long.join(DOT_GIT)).len(),
        MAX_FILE_NAME_BYTES
    );
}
