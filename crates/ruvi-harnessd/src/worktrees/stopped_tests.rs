//! What git or the daemon leaves when it is stopped halfway, and what the
//! daemon must not touch because it can't see it.

use std::fs;
use std::path::{Path, PathBuf};

use super::records::{Checkout, MAKING, REMOVING_PREFIX};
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
    run_git(&fx.own(), &lock);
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
    store
        .prepare_scratch(&scratch, &store.head().unwrap(), None)
        .unwrap();
    store.remove_scratch(&scratch).unwrap();

    fs::rename(&hidden, &theirs).unwrap();
    assert_eq!(run_git(&theirs, &["status", "--short"]), "M  a.txt");
}

/// The data directory got another name.
#[test]
fn an_agent_kept_elsewhere_is_not_touched() {
    let fx = fixture();
    let theirs = store(&fx).create("claude").unwrap();
    let hidden = fx.data.with_file_name("hidden");
    fs::rename(&fx.data, &hidden).unwrap();
    let old = WorktreeStore::open(&fx.repo, &hidden);

    let store = old.unwrap();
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

    fs::rename(&hidden, &fx.data).unwrap();
    assert_eq!(run_git(&theirs.path, &["status", "--short"]), "");
    let back = super::stopped_tests::store(&fx);
    assert_eq!(back.get("claude-1").unwrap(), theirs);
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
    assert_eq!(agent_refs(&fx.own()), "");
}

#[test]
fn a_half_made_scratch_worktree_is_made_again() {
    let fx = fixture();
    let store = store(&fx);
    let dir = fx.data.join("scratch");
    store
        .prepare_scratch(&dir, &store.head().unwrap(), None)
        .unwrap();
    unfinish(&fx, &dir);
    store
        .prepare_scratch(&dir, &store.head().unwrap(), None)
        .unwrap();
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
    run_git(&fx.own(), &["worktree", "lock", "--", &path]);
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
    leftovers::start_again(store.common_dir());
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
    let head = store.head().unwrap();
    store.prepare_scratch(&dir, &head, None).unwrap();
    leftovers::start_again(&fx.data);
    plant(&store.record_of(&dir).unwrap().join("index.lock"));
    store
        .prepare_scratch(&dir, &store.head().unwrap(), None)
        .unwrap();
    // The one the sandbox sees.
    let own = scratch_git(&dir);
    plant(&own.zone().dir.join("index.lock"));
    leftovers::start_again(&fx.data);
    fs::write(fx.repo.join("a.txt"), "two\n").unwrap();
    run_git(&fx.repo, &["commit", "--quiet", "-am", "two"]);
    store
        .prepare_scratch(&dir, &store.head().unwrap(), None)
        .unwrap();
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
    assert_eq!(agent_refs(&fx.own()), "");
    assert_eq!(store.list().unwrap(), []);
    assert_eq!(store.create("claude").unwrap().id, "claude-1");
}

/// The service can't write in the project's `.git` itself, and its config can
/// ask git to.
#[test]
fn no_setting_of_the_project_makes_git_write_elsewhere() {
    let fx = fixture();
    for (name, value) in [
        ("core.preferSymlinkRefs", "true"),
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
    let made = store.create("claude").unwrap();
    fs::write(made.path.join("a.txt"), "work\n").unwrap();
    store.checkpoint(&made.id, "m", &identity()).unwrap();
    let scratch = fx.data.join("scratch");
    store
        .prepare_scratch(&scratch, &store.head().unwrap(), None)
        .unwrap();
    assert_eq!(text_of(&fx.repo.join(".git/config")), config);
    assert_eq!(entries(), before);
    for name in ["gc.auto", "maintenance.auto"] {
        let off = store.repo().run(&["config", "--get", name]).unwrap();
        assert!(["0", "false"].contains(&off.as_str()), "{name} = {off}");
    }
}

/// Git locks the branch while it checks the files out.
#[test]
fn a_kill_in_the_middle_of_a_checkout_does_not_stop_the_agent_for_good() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    unfinish(&fx, &made.path);
    let branch = store.common_dir().join("refs/heads").join(&made.branch);
    let lock = || {
        leftovers::start_again(store.common_dir());
        plant(&branch.with_extension("lock"))
    };
    lock();
    assert!(store.get_or_remake(&made.id, || store.head()).unwrap().1);
    unfinish(&fx, &made.path);
    lock();
    let removed = store.remove(&made.id, true).unwrap();
    assert!(removed.branch_kept.is_none());
}

/// Git writes them one by one, and can be killed before the text is there.
#[test]
fn a_record_with_an_empty_file_stops_no_git() {
    for file in ["commondir", "gitdir", "HEAD"] {
        let fx = fixture();
        let made = store(&fx).create("claude").unwrap();
        let record = store(&fx).git_dir_of(&made).unwrap();
        let path = made.path.to_string_lossy();
        let lock = ["worktree", "lock", "--reason", MAKING, &path];
        run_git(&fx.own(), &lock);
        fs::write(record.join(file), "").unwrap();
        // The project's files come last.
        fs::remove_dir_all(&made.path).unwrap();
        fs::create_dir(&made.path).unwrap();
        if file != "gitdir" {
            let link = format!("gitdir: {}\n", record.display());
            fs::write(made.path.join(".git"), link).unwrap();
        }
        leftovers::start_again(&fx.data);
        let again = store(&fx);
        assert!(again.get(&made.id).unwrap().missing, "{file}");
        run_git(&fx.own(), &["branch", "other", &made.branch]);
        let (whole, _) = again.get_or_remake(&made.id, || again.head()).unwrap();
        assert!(!whole.missing && whole.path.join(".git").exists());
        run_git(&fx.own(), &["fsck"]);
    }
}

/// From here on, it can be of a git the user runs.
#[test]
fn a_new_lock_on_a_branch_is_respected() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    let branch = store.common_dir().join("refs/heads").join(&made.branch);
    let lock = plant(&branch.with_extension("lock"));
    let removed = store.remove(&made.id, true).unwrap();
    assert!(removed.branch_kept.is_some() && lock.exists());
}

/// In git's newer format of refs, `refs/heads` is a file.
#[test]
fn a_repository_without_a_directory_of_branches_has_no_locks_there() {
    let fx = fixture();
    let common = fx.data.join("common");
    fs::create_dir_all(common.join("refs")).unwrap();
    fs::write(common.join("refs/heads"), "").unwrap();
    leftovers::clear_branch(&common, "ruvi/agent/claude-1").unwrap();
}

/// Tests can leave one in the copy they ran in.
#[test]
fn a_scratch_worktree_with_a_closed_directory_is_used_again() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture();
    let store = store(&fx);
    let dir = fx.data.join("scratch");
    store
        .prepare_scratch(&dir, &store.head().unwrap(), None)
        .unwrap();
    let closed = dir.join("closed");
    fs::create_dir(&closed).unwrap();
    fs::write(closed.join("file"), "x").unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    store
        .prepare_scratch(&dir, &store.head().unwrap(), None)
        .unwrap();
    assert!(!closed.exists());
}

#[test]
fn a_record_with_a_relative_path_is_found() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    let record = store.git_dir_of(&made).unwrap();
    // `data/git/<key>/worktrees/claude-1` is five levels below what both are in.
    let path = made.path.strip_prefix(fx.repo.parent().unwrap()).unwrap();
    let relative = format!("../../../../../{}/.git\n", path.display());
    fs::write(record.join("gitdir"), relative).unwrap();
    assert_eq!(store.git_dir_of(&made).unwrap(), record);
}

/// Without the right to look, nobody knows that a worktree is gone.
#[cfg(unix)]
#[test]
fn a_worktree_that_can_not_be_entered_keeps_its_record() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    let rights = |mode| fs::set_permissions(&made.path, fs::Permissions::from_mode(mode));
    rights(0o000).unwrap();
    // Root can enter it anyway.
    let _ = store.forget(&made.path);
    rights(0o700).unwrap();
    assert!(store.record_of(&made.path).is_some());
}

/// An agent can take its owner's rights away, on any directory it made.
#[cfg(unix)]
#[test]
fn a_directory_without_rights_goes_too() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    let outside = fx.data.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o500)).unwrap();
    let closed = made.path.join("one/two");
    fs::create_dir_all(&closed).unwrap();
    fs::write(closed.join("file"), "x").unwrap();
    std::os::unix::fs::symlink(&outside, closed.join("link")).unwrap();
    for dir in [&closed, closed.parent().unwrap()] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    }
    store.remove(&made.id, true).unwrap();
    assert_eq!(fs::read_dir(store.base()).unwrap().count(), 0);
    let rights = fs::metadata(&outside).unwrap().permissions().mode();
    assert_eq!(rights & 0o777, 0o500, "a link is not followed");
}

/// A fetch can bring one.
#[test]
fn a_tag_with_the_name_of_a_branch_hides_no_agent() {
    let fx = fixture();
    let store = store(&fx);
    let made = store.create("claude").unwrap();
    run_git(&fx.own(), &["tag", &made.branch, &made.branch]);
    fs::remove_dir_all(&made.path).unwrap();
    run_git(&fx.own(), &["worktree", "prune"]);
    assert!(store.get(&made.id).unwrap().missing);
    let (again, _) = store.get_or_remake(&made.id, || store.head()).unwrap();
    assert_eq!(again, made);
    assert_eq!(store.create("claude").unwrap().id, "claude-2");
}

#[test]
fn a_branch_that_was_there_is_not_undone() {
    let fx = fixture();
    let store = store(&fx);
    let branch = "ruvi/agent/claude-1";
    let head = store.head().unwrap();
    run_git(&fx.own(), &["branch", branch, &head]);
    let new = Checkout::NewBranch(branch, &head);
    let made = store.add_worktree(&store.base().join("claude-1"), new, || Ok(()));
    assert!(made.is_err());
    assert_eq!(agent_refs(&fx.own()), branch);
}

/// Its Git data is inside the project around it, so nothing is made.
#[test]
fn a_submodule_says_why_no_agent_works_there() {
    let fx = fixture();
    let library = fx.repo.parent().unwrap().join("library");
    fs::rename(&fx.repo, &library).unwrap();
    fs::create_dir(&fx.repo).unwrap();
    run_git(&fx.repo, &["init", "--quiet"]);
    let path = library.to_string_lossy();
    let allow = "protocol.file.allow=always";
    let add = ["-c", allow, "submodule", "--quiet", "add", &path, "part"];
    run_git(&fx.repo, &add);
    let part = fx.repo.join("part");
    let error = WorktreeStore::open(&part, &fx.data).unwrap_err();
    assert!(matches!(&error, WorktreeError::NoProject(at) if *at == part));
    assert!(error.to_string().contains("submodule"), "{error}");
    assert!(!fx.data.exists());
}
