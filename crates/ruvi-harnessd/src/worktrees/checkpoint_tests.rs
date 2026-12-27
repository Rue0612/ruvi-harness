//! Checkpoints that are stopped at any step, after which the project deletes
//! what only it had.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::super::leftovers::start_again;
use super::super::own::tests::{identity, lose_the_project, open, save, start, unused_object};
use super::super::tests::{Fixture, fixture, run_git};
use super::super::{AgentWorktree, WorktreeStore};
use super::NextIndex;
use crate::git::Git;

/// The step after which a checkpoint is stopped.
#[derive(Clone, Copy, Debug)]
enum Stop {
    Add,
    WriteTree,
    Keep,
    Branch,
}

const STOPS: &[Stop] = &[Stop::Add, Stop::WriteTree, Stop::Keep, Stop::Branch];

/// Writes `text`, which the project has too, as a file nobody touched lately.
fn write(f: &Fixture, agent: &AgentWorktree, name: &str, text: &str) {
    unused_object(f, text);
    let file = agent.path.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text).unwrap();
    let past = SystemTime::now() - Duration::from_secs(60);
    let file = fs::File::options().append(true).open(&file).unwrap();
    file.set_modified(past).unwrap();
}

/// Runs a checkpoint up to `stop`, as when the daemon is killed there. Then the
/// project cleans up, and a new daemon starts.
fn stop_after(f: &Fixture, store: &WorktreeStore, agent: &AgentWorktree, stop: Stop) {
    let git = store.worktree_git(agent).unwrap();
    let record = store.git_dir_of(agent).unwrap();
    let old = git.run(&["rev-parse", "HEAD"]).unwrap();
    let next = NextIndex::of(&record).unwrap();
    let staged = Git::with_index(&record, &agent.path, &next.next);
    match stop {
        Stop::Add | Stop::WriteTree => {
            staged.run(&["add", "--all", "--", "."]).unwrap();
            if matches!(stop, Stop::WriteTree) {
                staged.run(&["write-tree"]).unwrap();
            }
        }
        Stop::Keep | Stop::Branch => {
            let new = store.commit_all(agent, &staged, &old, "m", &identity());
            let new = new.unwrap().unwrap();
            if matches!(stop, Stop::Branch) {
                git.run(&["update-ref", "HEAD", &new, &old]).unwrap();
            }
        }
    }
    std::mem::forget(next);
    run_git(&f.repo, &["gc", "--quiet", "--prune=now"]);
    start_again(&f.data);
}

fn text(dir: &Path, tip: &str, file: &str) -> String {
    run_git(dir, &["show", &format!("{tip}:{file}")])
}

/// Saves what is there, if something is, and answers the agent's commit.
fn save_again(f: &Fixture, store: &WorktreeStore, agent: &AgentWorktree) -> String {
    store.checkpoint(&agent.id, "m", &identity()).unwrap();
    assert!(!store.is_dirty(agent).unwrap());
    let tip = store.tip(&agent.path).unwrap();
    lose_the_project(f);
    run_git(store.common_dir(), &["fsck", "--strict"]);
    tip
}

#[test]
fn a_checkpoint_stopped_anywhere_does_not_stop_the_next_one() {
    for stop in STOPS {
        let f = fixture();
        let store = open(&f);
        let agent = start(&f, &store);
        write(&f, &agent, "a.txt", "draft\n");
        write(&f, &agent, "deep/new.txt", "new\n");
        unused_object(&f, "nowhere");
        std::os::unix::fs::symlink("nowhere", agent.path.join("link")).unwrap();
        stop_after(&f, &store, &agent, *stop);
        let tip = save_again(&f, &store, &agent);
        let own = store.common_dir();
        assert_eq!(text(own, &tip, "a.txt"), "draft", "{stop:?}");
        assert_eq!(text(own, &tip, "deep/new.txt"), "new", "{stop:?}");
        assert_eq!(text(own, &tip, "link"), "nowhere", "{stop:?}");
    }
}

/// Files are saved as if nothing had stopped, also when the agent goes on.
#[test]
fn how_lines_end_stays_after_a_stop() {
    for stop in STOPS {
        let f = fixture();
        let windows = "one\r\ntwo\r\n";
        for name in ["untouched.txt", "changed.txt", "again.txt"] {
            fs::write(f.repo.join(name), windows).unwrap();
        }
        run_git(&f.repo, &["add", "--all"]);
        run_git(&f.repo, &["commit", "--quiet", "-m", "windows"]);
        fs::write(f.repo.join(".gitattributes"), "* text=auto\n").unwrap();
        run_git(&f.repo, &["add", ".gitattributes"]);
        run_git(&f.repo, &["commit", "--quiet", "-m", "attributes"]);
        let store = open(&f);
        let agent = start(&f, &store);
        let old = store.tip(&agent.path).unwrap();
        write(&f, &agent, "changed.txt", "one\r\nthree\r\n");
        write(&f, &agent, "again.txt", "one\r\nfour\r\n");
        stop_after(&f, &store, &agent, *stop);
        fs::write(agent.path.join("again.txt"), "one\r\nfive\r\n").unwrap();
        let tip = save_again(&f, &store, &agent);
        let changed = run_git(store.common_dir(), &["diff", "--numstat", &old, &tip]);
        let expected = "1\t1\tagain.txt\n1\t1\tchanged.txt";
        assert_eq!(changed, expected, "{stop:?}");
    }
}

/// Git compares them to find a file that was renamed.
#[test]
fn a_renamed_file_that_changes_after_a_stop_is_saved() {
    for stop in STOPS {
        let f = fixture();
        let lines = "a line of the file\n".repeat(20);
        fs::write(f.repo.join("old.txt"), &lines).unwrap();
        run_git(&f.repo, &["add", "--all"]);
        run_git(&f.repo, &["commit", "--quiet", "-m", "old"]);
        let store = open(&f);
        let agent = start(&f, &store);
        fs::remove_file(agent.path.join("old.txt")).unwrap();
        write(&f, &agent, "new.txt", &format!("{lines}more\n"));
        stop_after(&f, &store, &agent, *stop);
        fs::write(agent.path.join("new.txt"), "other\n").unwrap();
        let tip = save_again(&f, &store, &agent);
        let own = store.common_dir();
        assert_eq!(text(own, &tip, "new.txt"), "other", "{stop:?}");
        let files = run_git(own, &["ls-tree", "--name-only", &tip]);
        assert!(!files.contains("old.txt"), "{stop:?}: {files}");
    }
}

/// A failed checkpoint leaves the worktree's index as it was, and no lock.
#[test]
fn a_failed_checkpoint_leaves_the_index() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join("a.txt"), "first\n").unwrap();
    save(&store, &agent);
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    let kept = store.common_dir().join("refs/ruvi/kept");
    let lock = kept.join(format!("{}.lock", agent.id));
    let listed = || {
        let git = store.worktree_git(&agent).unwrap();
        git.run(&["ls-files", "--stage"]).unwrap()
    };
    let before = listed();
    fs::write(&lock, "").unwrap();
    assert!(store.checkpoint(&agent.id, "m", &identity()).is_err());
    assert_eq!(listed(), before);
    assert!(!record.join("index.lock").exists());
    fs::remove_file(&lock).unwrap();
    save(&store, &agent);
    assert_ne!(listed(), before);
}

/// Somebody works there by hand, and their index is not replaced.
#[test]
fn the_lock_of_another_git_is_respected() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    store.worktree_git(&agent).unwrap();
    let lock = store.git_dir_of(&agent).unwrap().join("index.lock");
    fs::write(&lock, "theirs").unwrap();
    assert!(store.checkpoint(&agent.id, "m", &identity()).is_err());
    assert_eq!(fs::read_to_string(&lock).unwrap(), "theirs");
    fs::remove_file(&lock).unwrap();
    save(&store, &agent);
}
