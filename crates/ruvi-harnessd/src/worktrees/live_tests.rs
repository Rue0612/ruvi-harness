use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::super::tests::fixture;
use super::super::{WorktreeStore, leftovers};
use super::*;

const LONGEST: Duration = Duration::from_secs(20);

/// Starts `script` in `dir`. It ends with its input.
fn start(dir: &Path, script: &str) -> Child {
    Command::new("sh")
        .args(["-c", script])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_until(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < LONGEST);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Git can lock both from the repository itself.
#[test]
fn a_lock_stays_while_a_git_works_there() {
    for in_repository in [false, true] {
        a_lock_stays(in_repository);
    }
}

fn a_lock_stays(in_repository: bool) {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, &fx.data).unwrap();
    let agent = store.create("claude").unwrap();
    let place = if in_repository {
        store.common_dir()
    } else {
        &agent.path
    };
    let record = store.git_dir_of(&agent).unwrap();
    let index = record.join("index.lock");
    let branch = store.common_dir().join("refs/heads").join(&agent.branch);
    let locks = [index, branch.with_extension("lock")];
    for lock in &locks {
        std::fs::write(lock, "").unwrap();
    }
    let me = std::fs::metadata(&agent.path).unwrap().uid();
    // Who started this git is gone, so it is nobody's here.
    let script = "exec 3<&0; git cat-file --batch <&3 &";
    let mut starter = start(place, script);
    let input = starter.stdin.take();
    starter.wait().unwrap();
    wait_until(|| git_works_in(&[place], me));

    leftovers::start_again(store.common_dir());
    store.worktree_git(&agent).unwrap();
    assert!(locks.iter().all(|lock| lock.exists()));

    drop(input);
    wait_until(|| !git_works_in(&[place], me));
    store.worktree_git(&agent).unwrap();
    assert!(!locks.iter().any(|lock| lock.exists()));
}

#[test]
fn a_git_of_this_process_does_not_count() {
    let fx = fixture();
    let mut git = start(&fx.repo, "exec git cat-file --batch");
    wait_until(|| linux::is_git(git.id()));
    assert_eq!(
        linux::directory_of(git.id()).unwrap(),
        fx.repo.canonicalize().unwrap()
    );
    assert!(!git_works_in(&[&fx.repo], 0));
    drop(git.stdin.take());
    git.wait().unwrap();
}
