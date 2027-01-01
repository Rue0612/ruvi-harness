//! The files of an agent, committed or not.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use ruvi_harness_sandbox::{PROTECTED_WORKTREE_FILES, is_mount_placeholder};

use super::super::checkpoint::alone;
use super::super::own::tests::{open, save, start};
use super::super::tests::{fixture, run_git};
use super::Work;

#[test]
fn it_has_new_changed_and_deleted_files_and_leaves_the_worktree_as_it_was() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let head = store.tip(&agent.path).unwrap();
    let base = store.tree_of(&head).unwrap();
    let work = || store.work_since(&agent.id, &base).unwrap();
    let nothing = Work {
        tree: Some(base.clone()),
        changed: Vec::new(),
    };
    assert_eq!(work(), nothing);

    fs::remove_file(agent.path.join("a.txt")).unwrap();
    fs::write(agent.path.join("new é.txt"), "new\n").unwrap();
    let status = || run_git(&agent.path, &["status", "--porcelain"]);
    let before = status();
    let now = work();
    assert_eq!(now.tree, None);
    assert_eq!(now.changed, ["a.txt", "new é.txt"]);
    assert_eq!(status(), before);
    assert_eq!(store.tip(&agent.path).unwrap(), head);

    // After a checkpoint, the worktree is clean and reports its committed tree.
    save(&store, &agent);
    let tip = store.tip(&agent.path).unwrap();
    let committed = store.tree_of(&tip).unwrap();
    assert_eq!(
        work(),
        Work {
            tree: Some(committed),
            changed: vec!["a.txt".to_owned(), "new é.txt".to_owned()],
        }
    );
}

/// What the agent wrote and took back, such as a password, stays nowhere, and
/// dirty inspection creates neither `objects.look`, `index.next`, nor
/// `index.lock`, nor waits on the checkpoint lock.
#[test]
fn nothing_of_the_files_is_kept() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let head = store.tip(&agent.path).unwrap();
    let base = store.tree_of(&head).unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    let secret_path = agent.path.join("secret.txt");
    fs::write(&secret_path, "secret\n").unwrap();
    let blob_oid = run_git(&agent.path, &["hash-object", "secret.txt"]);

    // Hold the checkpoint lock to verify `work_since` never acquires `alone(&record)`.
    let _checkpoint_lock = alone(&record).unwrap();
    let now = store.work_since(&agent.id, &base).unwrap();
    assert_eq!(now.tree, None);
    assert_eq!(now.changed, ["secret.txt"]);
    assert!(!record.join("objects.look").exists());
    assert!(!record.join("index.next").exists());
    assert!(!record.join("index.lock").exists());
    let kept = store.repo().run(&["cat-file", "-e", &blob_oid]);
    assert!(kept.is_err(), "{kept:?}");
}

#[test]
fn reverted_edits_drop_out_of_changed() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let head = store.tip(&agent.path).unwrap();
    let base = store.tree_of(&head).unwrap();
    let file = agent.path.join("a.txt");
    let original = fs::read(&file).unwrap();

    fs::write(&file, "modified\n").unwrap();
    let dirty = store.work_since(&agent.id, &base).unwrap();
    assert_eq!(dirty.tree, None);
    assert_eq!(dirty.changed, ["a.txt"]);

    fs::write(&file, original).unwrap();
    let clean = store.work_since(&agent.id, &base).unwrap();
    assert_eq!(clean.tree, Some(base));
    assert_eq!(clean.changed, [""; 0]);
}

#[test]
fn mount_placeholders_are_excluded_from_changed_files() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let head = store.tip(&agent.path).unwrap();
    let base = store.tree_of(&head).unwrap();

    for rel in PROTECTED_WORKTREE_FILES {
        let placeholder = agent.path.join(rel);
        if let Some(parent) = placeholder.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&placeholder, b"").unwrap();
        fs::set_permissions(&placeholder, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(is_mount_placeholder(&placeholder), "{rel}");
    }

    let now = store.work_since(&agent.id, &base).unwrap();
    assert_eq!(now.tree, Some(base));
    assert_eq!(now.changed, [""; 0]);
}

#[test]
fn nested_repositories_are_never_entered() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let head = store.tip(&agent.path).unwrap();
    let base = store.tree_of(&head).unwrap();

    let nested = agent.path.join("vendor/nested");
    let marker = f.data.join("trap-ran");
    fs::create_dir_all(&nested).unwrap();
    run_git(&nested, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(nested.join("file.txt"), "base\n").unwrap();
    run_git(&nested, &["add", "--all"]);
    run_git(&nested, &["commit", "--quiet", "-m", "init"]);
    fs::write(nested.join(".gitattributes"), "* filter=trap\n").unwrap();
    let program = format!("touch '{}'; cat", marker.display());
    run_git(&nested, &["config", "filter.trap.clean", &program]);
    fs::write(nested.join("file.txt"), "text\n").unwrap();

    save(&store, &agent);
    fs::write(nested.join("file.txt"), "more\n").unwrap();

    let _ = store.work_since(&agent.id, &base).unwrap();
    assert!(!marker.exists(), "work_since entered nested repository");
}
