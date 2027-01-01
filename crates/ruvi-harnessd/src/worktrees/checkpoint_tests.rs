//! Checkpoints that are stopped at any step, after which the project deletes
//! what only it had.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::super::leftovers::start_again;
use super::super::own::tests::{identity, lose_the_project, open, save, start, unused_object};
use super::super::tests::{Fixture, fixture, run_git};
use super::super::tree_draft::TreeDraft;
use super::super::{AgentWorktree, WorktreeStore};
use super::{NextIndex, alone};

/// The step after which a checkpoint is stopped.
#[derive(Clone, Copy, Debug)]
enum Stop {
    Add,
    WriteTree,
    Keep,
    Index,
    Branch,
}

const STOPS: &[Stop] = &[
    Stop::Add,
    Stop::WriteTree,
    Stop::Keep,
    Stop::Index,
    Stop::Branch,
];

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
    let next = NextIndex::of(&record, &agent.path, &old).unwrap();
    let staged = &next.git;
    match stop {
        Stop::Add | Stop::WriteTree => {
            staged.run(&["add", "--all", "--", "."]).unwrap();
            if matches!(stop, Stop::WriteTree) {
                staged.run(&["write-tree"]).unwrap();
            }
        }
        Stop::Keep | Stop::Index | Stop::Branch => {
            let new = store.commit_all(agent, &next, &old, "m", &identity());
            let new = new.unwrap().unwrap();
            if !matches!(stop, Stop::Keep) {
                next.put().unwrap();
            }
            if matches!(stop, Stop::Branch) {
                git.run(&["update-ref", "HEAD", &new, &old]).unwrap();
            }
        }
    }
    fs::write(record.join("index.next.lock"), "").unwrap();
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

/// A commit has it already, or is about to.
#[test]
fn a_file_that_is_ignored_after_a_stop_stays() {
    for stop in [Stop::Index, Stop::Branch] {
        let f = fixture();
        let store = open(&f);
        let agent = start(&f, &store);
        write(&f, &agent, "n.gen", "made\n");
        stop_after(&f, &store, &agent, stop);
        fs::write(agent.path.join(".gitignore"), "*.gen\n").unwrap();
        let tip = save_again(&f, &store, &agent);
        assert_eq!(text(store.common_dir(), &tip, "n.gen"), "made", "{stop:?}");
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

/// An agent with a file that the ignore rules leave out now, and with work.
fn with_an_ignored_file(f: &Fixture) -> (WorktreeStore, AgentWorktree) {
    fs::write(f.repo.join("k.gen"), "kept\n").unwrap();
    run_git(&f.repo, &["add", "k.gen"]);
    fs::write(f.repo.join(".gitignore"), "*.gen\n").unwrap();
    run_git(&f.repo, &["add", ".gitignore"]);
    run_git(&f.repo, &["commit", "--quiet", "-m", "ignored"]);
    let store = open(f);
    let agent = start(f, &store);
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    (store, agent)
}

#[test]
fn a_worktree_without_an_index_is_saved_whole() {
    let f = fixture();
    let (store, agent) = with_an_ignored_file(&f);
    let index = store.git_dir_of(&agent).unwrap().join("index");
    fs::remove_file(&index).unwrap();
    let tip = save_again(&f, &store, &agent);
    assert_eq!(text(store.common_dir(), &tip, "k.gen"), "kept");
    assert_eq!(text(store.common_dir(), &tip, "a.txt"), "work");
    assert!(index.exists());
}

/// People delete a lock that is in their way, also in the middle of a checkpoint.
#[test]
fn a_deleted_lock_loses_no_file() {
    let f = fixture();
    let (store, agent) = with_an_ignored_file(&f);
    let old = store.tip(&agent.path).unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    let before = fs::read(record.join("index")).unwrap();
    let next = NextIndex::of(&record, &agent.path, &old).unwrap();
    let lock = record.join("index.lock");
    fs::remove_file(&lock).unwrap();
    let new = store.commit_all(&agent, &next, &old, "m", &identity());
    let new = new.unwrap().unwrap();
    assert_eq!(text(store.common_dir(), &new, "k.gen"), "kept");
    fs::write(&lock, "theirs").unwrap();
    assert!(next.put().is_err());
    assert_eq!(fs::read(record.join("index")).unwrap(), before);
    assert_eq!(fs::read_to_string(&lock).unwrap(), "theirs");
    fs::remove_file(&lock).unwrap();
    save(&store, &agent);
}

/// Git would take it for an empty one, and commit that files were deleted.
#[test]
fn nothing_is_committed_without_the_copy() {
    let f = fixture();
    let (store, agent) = with_an_ignored_file(&f);
    let old = store.tip(&agent.path).unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    let next = NextIndex::of(&record, &agent.path, &old).unwrap();
    fs::remove_file(&next.next).unwrap();
    let new = store.commit_all(&agent, &next, &old, "m", &identity());
    assert!(new.is_err(), "{new:?}");
}

#[test]
fn there_is_no_tree_without_the_copy() {
    let f = fixture();
    let (store, agent) = with_an_ignored_file(&f);
    let old = store.tip(&agent.path).unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    let next = NextIndex::of(&record, &agent.path, &old).unwrap();
    next.tree().unwrap();
    fs::remove_file(&next.next).unwrap();
    assert!(next.tree().is_err());
}

/// What a stopped git left does not stop the next checkpoint.
#[test]
fn an_old_copy_is_replaced() {
    let f = fixture();
    let (store, agent) = with_an_ignored_file(&f);
    store.worktree_git(&agent).unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    for file in ["index.next", "index.next.lock"] {
        fs::write(record.join(file), "half").unwrap();
    }
    save(&store, &agent);
    assert!(!record.join("index.next").exists());
    assert!(!record.join("index.next.lock").exists());
}

/// Git reads a file again when it is as new as the index.
#[test]
fn the_copy_is_as_old_as_the_index() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let old = store.tip(&agent.path).unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    let past = SystemTime::now() - Duration::from_secs(60);
    let index = fs::File::options().append(true).open(record.join("index"));
    index.unwrap().set_modified(past).unwrap();
    let next = NextIndex::of(&record, &agent.path, &old).unwrap();
    let time = |file: &Path| fs::metadata(file).unwrap().modified().unwrap();
    assert_eq!(time(&next.next), time(&next.own));
}

/// Accepted code with a file that the ignore rules leave out.
fn accepted(store: &WorktreeStore, agent: &AgentWorktree, scratch: &Path) -> (String, String) {
    let old = store.tip(&agent.path).unwrap();
    let draft = TreeDraft::new(store, scratch.join("index")).unwrap();
    draft.read(&old).unwrap();
    draft.put("new.gen", None, "accepted\n").unwrap();
    let new = WorktreeStore::commit_accepted(&draft, &old, &identity()).unwrap();
    (old, new)
}

/// Else the next checkpoint would take the accepted file out of the branch.
#[test]
fn accepted_code_changes_nothing_while_another_git_works() {
    let f = fixture();
    let (store, agent) = with_an_ignored_file(&f);
    let scratch = tempfile::tempdir().unwrap();
    let (old, new) = accepted(&store, &agent, scratch.path());
    fs::write(agent.path.join("new.gen"), "accepted\n").unwrap();
    let lock = store.git_dir_of(&agent).unwrap().join("index.lock");
    fs::write(&lock, "theirs").unwrap();
    let advance = || store.advance(&agent.path, &agent.branch, (&old, &new));
    assert!(advance().is_err());
    assert_eq!(store.tip(&agent.path).unwrap(), old);
    fs::remove_file(&lock).unwrap();
    advance().unwrap();
    let tip = save_again(&f, &store, &agent);
    assert_eq!(text(store.common_dir(), &tip, "new.gen"), "accepted");
    assert_eq!(text(store.common_dir(), &tip, "k.gen"), "kept");
}

/// The branch moves last, so what stops there leaves no file out.
#[test]
fn accepted_code_that_was_stopped_stays() {
    let f = fixture();
    let (store, agent) = with_an_ignored_file(&f);
    let scratch = tempfile::tempdir().unwrap();
    let (old, new) = accepted(&store, &agent, scratch.path());
    fs::write(agent.path.join("new.gen"), "accepted\n").unwrap();
    let branch = store.common_dir().join("refs/heads").join(&agent.branch);
    let lock = branch.with_file_name(format!("{}.lock", agent.id));
    store.worktree_git(&agent).unwrap();
    fs::write(&lock, "").unwrap();
    assert!(
        store
            .advance(&agent.path, &agent.branch, (&old, &new))
            .is_err()
    );
    fs::remove_file(&lock).unwrap();
    assert_eq!(store.tip(&agent.path).unwrap(), old);
    let tip = save_again(&f, &store, &agent);
    assert_eq!(text(store.common_dir(), &tip, "new.gen"), "accepted");
}

/// The checkpoint itself moves the branch last too.
#[test]
fn a_file_stays_when_the_branch_could_not_move() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join("n.gen"), "made\n").unwrap();
    let branch = store.common_dir().join("refs/heads").join(&agent.branch);
    let lock = branch.with_file_name(format!("{}.lock", agent.id));
    store.worktree_git(&agent).unwrap();
    fs::write(&lock, "").unwrap();
    assert!(store.checkpoint(&agent.id, "m", &identity()).is_err());
    fs::remove_file(&lock).unwrap();
    fs::write(agent.path.join(".gitignore"), "*.gen\n").unwrap();
    let tip = save_again(&f, &store, &agent);
    assert_eq!(text(store.common_dir(), &tip, "n.gen"), "made");
}

/// Git reads again only the files that it doesn't know the time of.
#[test]
fn accepted_code_keeps_how_its_lines_end() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let scratch = tempfile::tempdir().unwrap();
    let old = store.tip(&agent.path).unwrap();
    let draft = TreeDraft::new(&store, scratch.path().join("index")).unwrap();
    draft.read(&old).unwrap();
    draft.put("w.txt", None, "one\r\n").unwrap();
    let new = WorktreeStore::commit_accepted(&draft, &old, &identity()).unwrap();
    write(&f, &agent, "w.txt", "one\r\n");
    store
        .advance(&agent.path, &agent.branch, (&old, &new))
        .unwrap();
    fs::write(agent.path.join(".gitattributes"), "*.txt text\n").unwrap();
    let tip = save_again(&f, &store, &agent);
    let changed = run_git(store.common_dir(), &["diff", "--name-only", &new, &tip]);
    assert_eq!(changed, ".gitattributes");
}

/// It would find the index locked.
#[test]
fn accepted_code_waits_for_a_checkpoint() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let old = store.tip(&agent.path).unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    let only = alone(&record).unwrap();
    let next = NextIndex::of(&record, &agent.path, &old).unwrap();
    std::thread::scope(|scope| {
        let advance = scope.spawn(|| store.advance(&agent.path, &agent.branch, (&old, &old)));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!advance.is_finished());
        drop(next);
        drop(only);
        advance.join().unwrap().unwrap();
    });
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

/// A look that locks the index makes a checkpoint at that moment fail.
#[test]
fn a_look_at_the_worktree_never_writes_its_index() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let index = store.git_dir_of(&agent).unwrap().join("index");
    let tracked = run_git(&agent.path, &["ls-files"]);
    let tracked = agent.path.join(tracked.lines().next().unwrap());
    // The same text with another time, which Git would note in the index.
    let past = SystemTime::now() - Duration::from_secs(60);
    let file = fs::File::options().append(true).open(&tracked).unwrap();
    file.set_modified(past).unwrap();
    let before = fs::read(&index).unwrap();
    assert!(!store.is_dirty(&agent).unwrap());
    assert!(before == fs::read(&index).unwrap(), "the index was written");
}
