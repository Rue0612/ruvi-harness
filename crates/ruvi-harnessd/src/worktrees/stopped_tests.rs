//! What git or the daemon leaves when it is stopped halfway, and what the
//! daemon must not touch because it can't see it.

use std::fs;
use std::path::{Path, PathBuf};

use super::records::{MAKING, REMOVING_PREFIX};
use super::scratch::scratch_git;
use super::tests::{Fixture, agent_refs, fixture, run_git};
use super::*;

fn store(fx: &Fixture) -> WorktreeStore {
    WorktreeStore::open(&fx.repo, &fx.data).unwrap()
}

fn identity() -> Identity {
    Identity {
        name: "t".to_owned(),
        email: "t@example.invalid".to_owned(),
    }
}

/// Leaves `worktree` as a git that was killed while it made it does.
fn unfinish(fx: &Fixture, path: &Path) {
    let text = path.to_string_lossy();
    let lock = ["worktree", "lock", "--reason", MAKING, "--", &text];
    run_git(&fx.repo, &lock);
    fs::remove_file(path.join("a.txt")).unwrap();
}

fn text_of(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// The service sees neither the user's other worktrees nor, for git, whether
/// they are gone.
#[test]
fn a_worktree_that_can_not_be_seen_keeps_its_record() {
    let fx = fixture();
    let root = fx.repo.parent().unwrap();
    let (theirs, hidden) = (root.join("theirs"), root.join("hidden"));
    let path = theirs.to_string_lossy();
    run_git(&fx.repo, &["worktree", "add", "--quiet", "--detach", &path]);
    fs::write(theirs.join("a.txt"), "staged\n").unwrap();
    run_git(&theirs, &["add", "a.txt"]);
    fs::rename(&theirs, &hidden).unwrap();

    let store = store(&fx);
    let made = store.create("claude").unwrap();
    fs::remove_dir_all(&made.path).unwrap();
    store.get_or_remake(&made.id, || store.head()).unwrap();
    store.remove(&made.id, true).unwrap();
    let scratch = fx.data.join("scratch");
    store.prepare_scratch(&scratch, "HEAD", None).unwrap();
    store.remove_scratch(&scratch).unwrap();

    fs::rename(&hidden, &theirs).unwrap();
    assert_eq!(run_git(&theirs, &["status", "--short"]), "M  a.txt");
}

/// Copies kept by another data directory, such as one of an older version.
#[test]
fn an_agent_kept_elsewhere_is_not_touched() {
    let fx = fixture();
    let old = WorktreeStore::open(&fx.repo, &fx.data.join("old")).unwrap();
    let theirs = old.create("claude").unwrap();
    let hidden = fx.data.join("hidden");
    fs::rename(&theirs.path, &hidden).unwrap();

    let store = store(&fx);
    assert_eq!(store.list().unwrap(), []);
    let errors = [
        store.get("claude-1").map(drop),
        store.remove("claude-1", true).map(drop),
        store.place_of("claude-1").map(drop),
        store.get_or_remake("claude-1", || store.head()).map(drop),
    ];
    for error in errors {
        assert!(
            matches!(&error, Err(WorktreeError::Elsewhere { path, .. }) if *path == theirs.path),
            "{error:?}"
        );
    }
    assert_eq!(store.create("claude").unwrap().id, "claude-2");

    fs::rename(&hidden, &theirs.path).unwrap();
    assert_eq!(run_git(&theirs.path, &["status", "--short"]), "");
    assert_eq!(old.list().unwrap(), [theirs]);
}

/// Taken for a whole one, the next checkpoint would delete the files git had
/// not written yet.
#[test]
fn a_half_made_worktree_is_made_again() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    unfinish(&fx, &made.path);

    assert!(store.get(&made.id).unwrap().missing);
    assert!(store.checkpoint(&made.id, "m", &identity()).is_err());
    let (again, remade) = store.get_or_remake(&made.id, || store.head()).unwrap();
    assert_eq!((&again, remade), (&made, true));
    assert_eq!(store.get(&made.id).unwrap(), made, "and not locked");
    assert_eq!(text_of(&made.path.join("a.txt")), "one\n");
    assert_eq!(store.checkpoint(&made.id, "m", &identity()).unwrap(), None);
}

#[test]
fn a_half_made_worktree_can_be_removed() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    unfinish(&fx, &made.path);
    store.remove(&made.id, false).unwrap();
    assert!(!made.path.exists());
    assert_eq!(store.list().unwrap(), []);
    assert_eq!(agent_refs(&fx.repo), "");
}

#[test]
fn a_half_made_scratch_worktree_is_made_again() {
    let fx = fixture();
    let store = store(&fx);
    let dir = fx.data.join("scratch");
    store.prepare_scratch(&dir, "HEAD", None).unwrap();
    unfinish(&fx, &dir);
    store.prepare_scratch(&dir, "HEAD", None).unwrap();
    assert_eq!(text_of(&dir.join("a.txt")), "one\n");
    unfinish(&fx, &dir);
    store.remove_scratch(&dir).unwrap();
    assert!(!dir.exists() && store.record_of(&dir).is_none());
}

/// The files go in one step, so a removal that stops never leaves a worktree
/// that looks whole. What is left of it goes with the next one.
#[test]
fn what_a_stopped_removal_left_goes_with_the_next() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    fs::write(made.path.join("a.txt"), "work\n").unwrap();
    store.checkpoint(&made.id, "m", &identity()).unwrap();
    let left = store.base().join(format!("{REMOVING_PREFIX}claude-1-0"));
    fs::rename(&made.path, &left).unwrap();
    fs::remove_file(left.join("a.txt")).unwrap();

    assert!(store.get(&made.id).unwrap().missing);
    let (again, remade) = store.get_or_remake(&made.id, || store.head()).unwrap();
    assert!(remade);
    assert_eq!(text_of(&again.path.join("a.txt")), "work\n");
    store.remove(&made.id, true).unwrap();
    assert_eq!(fs::read_dir(store.base()).unwrap().count(), 0);
}

/// The user may lock it after the daemon looked.
#[test]
fn a_locked_worktree_is_not_cleaned() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    let path = made.path.to_string_lossy();
    run_git(&fx.repo, &["worktree", "lock", "--", &path]);
    assert!(matches!(
        store.clean(&made),
        Err(WorktreeError::Locked { .. })
    ));
    assert!(made.path.join("a.txt").exists());
}

fn plant(path: &Path) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "").unwrap();
    path.to_path_buf()
}

#[test]
fn a_lock_git_left_does_not_stop_an_agent_for_good() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    let record = store.git_dir_of(&made).unwrap();
    let branch = store.common_dir().join("refs/heads").join(&made.branch);
    plant(&record.join("index.lock"));
    plant(&record.join("HEAD.lock"));
    plant(&branch.with_extension("lock"));
    fs::write(made.path.join("a.txt"), "work\n").unwrap();
    assert!(
        store
            .checkpoint(&made.id, "m", &identity())
            .unwrap()
            .is_some()
    );
    // From here on, a lock is of a git that runs.
    let lock = plant(&record.join("index.lock"));
    fs::write(made.path.join("a.txt"), "more\n").unwrap();
    assert!(store.checkpoint(&made.id, "m", &identity()).is_err());
    assert!(lock.exists());
}

#[test]
fn a_lock_git_left_on_a_new_branch_does_not_stop_new_agents() {
    let fx = fixture();
    let store = store(&fx);
    plant(
        &store
            .common_dir()
            .join("refs/heads/ruvi/agent/claude-1.lock"),
    );
    assert_eq!(store.create("claude").unwrap().id, "claude-1");
}

#[test]
fn a_lock_git_left_does_not_stop_the_proofs_for_good() {
    let fx = fixture();
    let store = store(&fx);
    let dir = fx.data.join("scratch");
    let path = dir.to_string_lossy();
    run_git(&fx.repo, &["worktree", "add", "--quiet", "--detach", &path]);
    plant(&store.record_of(&dir).unwrap().join("index.lock"));
    store.prepare_scratch(&dir, "HEAD", None).unwrap();
    // The one the sandbox sees.
    let own = scratch_git(&dir);
    plant(&own.zone().dir.join("index.lock"));
    fs::write(fx.repo.join("a.txt"), "two\n").unwrap();
    run_git(&fx.repo, &["commit", "--quiet", "-am", "two"]);
    store.prepare_scratch(&dir, "HEAD", None).unwrap();
}

/// A full disk stops git after it made the branch.
#[test]
fn a_worktree_that_could_not_be_made_leaves_nothing() {
    let fx = fixture();
    let store = store(&fx);
    let blob = run_git(&fx.repo, &["rev-parse", "HEAD:a.txt"]);
    let object = fx.repo.join(".git/objects").join(&blob[..2]);
    let (object, away) = (object.join(&blob[2..]), fx.data.join("object"));
    fs::create_dir_all(&fx.data).unwrap();
    fs::rename(&object, &away).unwrap();
    assert!(store.create("claude").is_err());
    fs::rename(&away, &object).unwrap();
    assert_eq!(agent_refs(&fx.repo), "");
    assert_eq!(store.list().unwrap(), []);
    assert_eq!(store.create("claude").unwrap().id, "claude-1");
}

/// The service can't write in the project's `.git` itself, and its config can
/// ask git to.
#[test]
fn no_setting_of_the_project_makes_git_write_elsewhere() {
    let fx = fixture();
    for (name, value) in [
        ("branch.autoSetupMerge", "always"),
        ("branch.autoSetupRebase", "always"),
        ("gc.auto", "1"),
        ("maintenance.auto", "true"),
        ("rerere.enabled", "true"),
        ("worktree.useRelativePaths", "true"),
    ] {
        run_git(&fx.repo, &["config", name, value]);
    }
    let entries = || {
        let mut names: Vec<_> = fs::read_dir(fx.repo.join(".git"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != "worktrees")
            .collect();
        names.sort();
        names
    };
    let (config, before) = (text_of(&fx.repo.join(".git/config")), entries());
    let store = store(&fx);
    let made = store.create_at("claude", "main").unwrap();
    fs::write(made.path.join("a.txt"), "work\n").unwrap();
    store.checkpoint(&made.id, "m", &identity()).unwrap();
    let scratch = fx.data.join("scratch");
    store.prepare_scratch(&scratch, "main", None).unwrap();
    assert_eq!(text_of(&fx.repo.join(".git/config")), config);
    assert_eq!(entries(), before);
    for name in ["gc.auto", "maintenance.auto"] {
        let off = store.repo().run(&["config", "--get", name]).unwrap();
        assert!(["0", "false"].contains(&off.as_str()), "{name} = {off}");
    }
}

/// Git deletes the directory with the user's last worktree. In the sandbox
/// only Ruvi can make it again.
#[test]
fn missing_records_are_said() {
    let fx = fixture();
    fs::write(fx.repo.join(".git/worktrees"), "").unwrap();
    assert!(matches!(
        store(&fx).create("claude"),
        Err(WorktreeError::NoRecords(_))
    ));
    assert_eq!(agent_refs(&fx.repo), "");
}
