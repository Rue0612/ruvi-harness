//! Who may take the worktree of an agent, on real git repositories and with
//! real processes.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use super::super::hardening_tests::{Fixture, fixture, run_git};
use super::*;

/// What a daemon wrote before the kernel's lock said who is there. The number
/// is that of a process that runs.
const LIVE_OLD: &str = "ruvi-harness:pid:1";
/// The same, and no process has this number.
const DEAD_OLD: &str = "ruvi-harness:pid:2000000000";
/// Tells [`other_daemon`] where to work: the project, the data and the agent.
const OTHER_DAEMON: [&str; 3] = ["OTHER_REPO", "OTHER_DATA", "OTHER_ID"];
const HELD: &str = "other daemon holds it";

struct Agent {
    fx: Fixture,
    store: WorktreeStore,
    id: String,
    path: PathBuf,
}

impl Agent {
    fn new() -> Self {
        let fx = fixture();
        let store = WorktreeStore::open(&fx.repo, &fx.data).unwrap();
        let made = store.create("claude").unwrap();
        Self {
            fx,
            store,
            id: made.id,
            path: made.path,
        }
    }

    fn reason(&self) -> Option<String> {
        self.store.get(&self.id).unwrap().locked_reason
    }

    fn lock_in_git(&self, reason: &str) {
        let path = self.path.to_str().unwrap();
        run_git(
            &self.fx.repo,
            &["worktree", "lock", "--reason", reason, "--", path],
        );
    }

    /// Neither the cleaning nor `:harness discard` takes the files.
    fn assert_kept(&self) {
        let _ = self.store.unlock_left(&self.id);
        let removed = self.store.remove(&self.id, true);
        assert!(matches!(removed, Err(WorktreeError::Locked { .. })));
        assert!(self.path.join("tracked.txt").exists());
    }

    fn assert_can_go(&self) {
        self.store.unlock_left(&self.id).unwrap();
        self.store.remove(&self.id, false).unwrap();
        assert!(!self.path.exists());
    }

    /// Another process that has an agent in this worktree.
    fn other_daemon(&self) -> Child {
        let values = [
            self.fx.repo.as_os_str(),
            self.fx.data.as_os_str(),
            self.id.as_ref(),
        ];
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "worktrees::locks::tests::other_daemon"])
            .arg("--nocapture")
            .envs(OTHER_DAEMON.into_iter().zip(values))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let held = lines.map_while(Result::ok).any(|l| l.contains(HELD));
        assert!(held, "the other daemon got no lock");
        child
    }
}

/// Not a test of its own: the process [`Agent::other_daemon`] starts.
#[test]
fn other_daemon() {
    let [Some(repo), Some(data), Some(id)] = OTHER_DAEMON.map(std::env::var_os) else {
        return;
    };
    let store = WorktreeStore::open(repo.as_ref(), data.as_ref()).unwrap();
    let _lock = store.lock_for_agent(id.to_str().unwrap()).unwrap().unwrap();
    println!("{HELD}");
    // Until it is killed, or the test that started it is gone.
    let _ = std::io::stdin().read_line(&mut String::new());
}

#[test]
fn the_lock_of_an_agent_ends_with_it() {
    let agent = Agent::new();
    let lock = agent.store.lock_for_agent(&agent.id).unwrap();
    assert!(lock.is_some());
    assert_eq!(agent.reason().as_deref(), Some(AGENT_LOCK_REASON));
    agent.assert_kept();
    assert_eq!(agent.reason().as_deref(), Some(AGENT_LOCK_REASON));

    drop(lock);
    assert_eq!(agent.reason(), None);
    agent.assert_can_go();
}

#[test]
fn a_worktree_has_one_agent() {
    let agent = Agent::new();
    let _lock = agent.store.lock_for_agent(&agent.id).unwrap();
    let second = agent.store.lock_for_agent(&agent.id);
    assert!(matches!(second, Err(WorktreeError::Locked { .. })));
    agent.assert_kept();
}

/// Also with the lock in Git taken away by hand in a terminal.
#[test]
fn an_agent_of_another_daemon_keeps_its_worktree_until_that_is_killed() {
    let agent = Agent::new();
    let mut other = agent.other_daemon();
    agent.assert_kept();
    let mine = agent.store.lock_for_agent(&agent.id);
    assert!(matches!(mine, Err(WorktreeError::Locked { .. })));
    agent
        .store
        .unlock_entry(&agent.store.get(&agent.id).unwrap())
        .unwrap();
    let mine = agent.store.lock_for_agent(&agent.id);
    assert!(matches!(mine, Err(WorktreeError::Locked { .. })));
    agent.assert_kept();
    let entry = agent.store.get(&agent.id).unwrap();
    assert!(agent.store.clean(&entry).is_err());
    agent.lock_in_git(AGENT_LOCK_REASON);

    // `SIGKILL`: it cleans nothing.
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(agent.reason().as_deref(), Some(AGENT_LOCK_REASON));
    agent.assert_can_go();
}

#[test]
fn an_agent_goes_on_in_the_worktree_of_a_daemon_that_was_killed() {
    let agent = Agent::new();
    let mut other = agent.other_daemon();
    other.kill().unwrap();
    other.wait().unwrap();

    let lock = agent.store.lock_for_agent(&agent.id).unwrap();
    assert!(lock.is_some());
    agent.assert_kept();
    drop(lock);
    assert_eq!(agent.reason(), None);
}

#[test]
fn a_lock_of_the_user_stays() {
    let agent = Agent::new();
    for reason in ["mine", ""] {
        agent.lock_in_git(reason);
        assert!(agent.store.lock_for_agent(&agent.id).unwrap().is_none());
        agent.assert_kept();
        assert_eq!(agent.reason().as_deref(), Some(reason));
        agent
            .store
            .unlock_entry(&agent.store.get(&agent.id).unwrap())
            .unwrap();
    }
}

/// Its number says nothing in a sandbox, so nobody knows who has the files.
#[test]
fn a_lock_of_an_older_version_stays_and_says_how_to_end_it() {
    for reason in [LIVE_OLD, DEAD_OLD] {
        let agent = Agent::new();
        agent.lock_in_git(reason);
        assert!(agent.store.lock_for_agent(&agent.id).unwrap().is_none());
        agent.assert_kept();
        assert_eq!(agent.reason().as_deref(), Some(reason));

        let problem = agent.store.remove(&agent.id, true).unwrap_err().to_string();
        let command = format!("git worktree unlock {}", agent.id);
        assert!(problem.contains(&command), "{problem}");
        let command: Vec<&str> = command.split(' ').skip(1).collect();
        run_git(&agent.fx.repo, &command);
        agent.assert_can_go();
    }
}

/// The computer went off with the agent running, and its worktree was deleted.
/// There are no files left to keep.
#[test]
fn a_locked_worktree_that_is_gone_is_made_again() {
    for reason in [AGENT_LOCK_REASON, DEAD_OLD] {
        let agent = Agent::new();
        agent.lock_in_git(reason);
        std::fs::remove_dir_all(&agent.path).unwrap();

        agent.store.unlock_left(&agent.id).unwrap();
        let start = || Ok("HEAD".to_owned());
        let (again, remade) = agent.store.get_or_remake(&agent.id, start).unwrap();
        assert!(remade);
        assert!(again.path.join("tracked.txt").exists());
    }
}

/// As on a network disk without locks: nobody knows whether an agent is there.
#[test]
fn a_worktree_that_cannot_be_locked_is_kept_and_gets_no_agent() {
    let agent = Agent::new();
    agent.lock_in_git(AGENT_LOCK_REASON);
    let no_locks = |_: File| Err(FileLockError::Io(io::ErrorKind::Unsupported.into()));
    let left = agent.store.unlock_left_with(&agent.id, no_locks);
    assert!(matches!(left, Err(WorktreeError::NoLocks { .. })));
    let lock = agent.store.lock_for_agent_with(&agent.id, no_locks);
    assert!(matches!(lock, Err(WorktreeError::NoLocks { .. })));
    assert_eq!(agent.reason().as_deref(), Some(AGENT_LOCK_REASON));
}
