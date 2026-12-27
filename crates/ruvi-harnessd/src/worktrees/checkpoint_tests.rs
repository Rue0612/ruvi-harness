//! Checkpoints that were stopped, after which the project deleted what only it
//! had.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::super::own::tests::{identity, lose_the_project, open, save, start, unused_object};
use super::super::tests::{Fixture, fixture, run_git};
use super::super::{AgentWorktree, WorktreeStore};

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

/// Runs the first steps of a checkpoint, then the project cleans up.
fn stop_after(f: &Fixture, store: &WorktreeStore, agent: &AgentWorktree, steps: &[&[&str]]) {
    let git = store.worktree_git(agent).unwrap();
    for step in steps {
        git.run(step).unwrap();
    }
    run_git(&f.repo, &["gc", "--quiet", "--prune=now"]);
}

const ADD: &[&str] = &["add", "--all", "--", "."];
const WRITE_TREE: &[&str] = &["write-tree"];

fn text(dir: &Path, tip: &str, file: &str) -> String {
    run_git(dir, &["show", &format!("{tip}:{file}")])
}

#[test]
fn a_stopped_checkpoint_does_not_stop_the_next_one() {
    // The second leaves an index that git takes for whole.
    for steps in [&[ADD][..], &[ADD, WRITE_TREE][..]] {
        let f = fixture();
        let store = open(&f);
        let agent = start(&f, &store);
        write(&f, &agent, "a.txt", "draft\n");
        write(&f, &agent, "deep/new.txt", "new\n");
        std::os::unix::fs::symlink("nowhere", agent.path.join("link")).unwrap();
        unused_object(&f, "nowhere");
        stop_after(&f, &store, &agent, steps);
        let tip = save(&store, &agent);
        lose_the_project(&f);
        let own = store.common_dir();
        assert_eq!(text(own, &tip, "a.txt"), "draft");
        assert_eq!(text(own, &tip, "deep/new.txt"), "new");
        assert_eq!(text(own, &tip, "link"), "nowhere");
        run_git(own, &["fsck", "--strict"]);
    }
}

/// Root reads it anyway.
#[test]
fn a_lost_file_that_the_agent_closed_is_read() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    write(&f, &agent, "a.txt", "draft\n");
    write(&f, &agent, "new.txt", "new\n");
    stop_after(&f, &store, &agent, &[ADD, WRITE_TREE]);
    for name in ["a.txt", "new.txt"] {
        fs::set_permissions(agent.path.join(name), fs::Permissions::from_mode(0o0)).unwrap();
    }
    let tip = save(&store, &agent);
    assert_eq!(text(store.common_dir(), &tip, "a.txt"), "draft");
    assert_eq!(text(store.common_dir(), &tip, "new.txt"), "new");
}

/// How the other files are saved stays as it was.
#[test]
fn only_what_is_lost_is_read_again() {
    let f = fixture();
    let windows = "one\r\ntwo\r\n";
    fs::write(f.repo.join("untouched.txt"), windows).unwrap();
    fs::write(f.repo.join("changed.txt"), windows).unwrap();
    run_git(&f.repo, &["add", "--all"]);
    run_git(&f.repo, &["commit", "--quiet", "-m", "windows"]);
    fs::write(f.repo.join(".gitattributes"), "* text=auto\n").unwrap();
    run_git(&f.repo, &["add", "--all"]);
    run_git(&f.repo, &["commit", "--quiet", "-m", "attributes"]);
    let store = open(&f);
    let agent = start(&f, &store);
    write(&f, &agent, "changed.txt", "one\r\nthree\r\n");
    stop_after(&f, &store, &agent, &[ADD, WRITE_TREE]);
    let old = store.tip(&agent.path).unwrap();
    let tip = save(&store, &agent);
    let own = store.common_dir();
    let changed = run_git(own, &["diff", "--numstat", &old, &tip]);
    assert_eq!(changed, "1\t1\tchanged.txt");
}

/// One that somebody put in the index by hand would not get back in.
#[test]
fn an_ignored_file_in_the_index_stays() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join(".gitignore"), "*.log\n").unwrap();
    write(&f, &agent, "by-hand.log", "kept\n");
    write(&f, &agent, "gone.log", "deleted\n");
    let force: &[&str] = &["add", "--force", "by-hand.log", "gone.log"];
    stop_after(&f, &store, &agent, &[ADD, force, WRITE_TREE]);
    fs::remove_file(agent.path.join("gone.log")).unwrap();
    let tip = save(&store, &agent);
    let own = store.common_dir();
    assert_eq!(text(own, &tip, "by-hand.log"), "kept");
    let files = run_git(own, &["ls-tree", "--name-only", &tip]);
    assert!(!files.contains("gone.log"), "{files}");
}

/// A file that changed since is saved as it is now.
#[test]
fn a_file_deleted_or_changed_meanwhile_is_saved_as_it_is() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    write(&f, &agent, "a.txt", "draft\n");
    write(&f, &agent, "b.txt", "other\n");
    stop_after(&f, &store, &agent, &[ADD, WRITE_TREE]);
    fs::remove_file(agent.path.join("a.txt")).unwrap();
    fs::write(agent.path.join("b.txt"), "later\n").unwrap();
    let tip = save(&store, &agent);
    let own = store.common_dir();
    assert_eq!(text(own, &tip, "b.txt"), "later");
    let files = run_git(own, &["ls-tree", "--name-only", &tip]);
    assert!(!files.contains("a.txt"), "{files}");
}

/// An error that has another cause is told, and nothing is read again.
#[test]
fn another_error_stays_the_error() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join("a.txt"), "first\n").unwrap();
    save(&store, &agent);
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    fs::write(record.join("index.lock"), "").unwrap();
    assert!(store.checkpoint(&agent.id, "m", &identity()).is_err());
    fs::remove_file(record.join("index.lock")).unwrap();
    save(&store, &agent);
}
