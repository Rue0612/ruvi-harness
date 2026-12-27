//! Accepted code on an agent's branch, on real repositories.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::worktrees::tree_draft::TreeDraft;
use crate::worktrees::{AgentGit, AgentWorktree, Identity, WorktreeError, WorktreeStore};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

fn identity() -> Identity {
    Identity {
        name: "h".to_owned(),
        email: "h@example.invalid".to_owned(),
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
    store: WorktreeStore,
    agent: AgentWorktree,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "--quiet", "-m", "first"]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let agent = store.create("b").unwrap();
    Fixture {
        tmp,
        repo,
        store,
        agent,
    }
}

impl Fixture {
    /// Brings `text` at `path` to the agent's branch, as accepted code.
    fn accept(&self, path: &str, text: &str) -> String {
        let tip = self.store.tip(&self.agent.path).unwrap();
        let draft = TreeDraft::new(&self.store, self.tmp.path().join("index")).unwrap();
        draft.read(&tip).unwrap();
        draft.put(path, None, text).unwrap();
        let new = WorktreeStore::commit_accepted(&draft, &tip, &identity()).unwrap();
        self.store
            .advance(&self.agent.path, &self.agent.branch, (&tip, &new))
            .unwrap();
        new
    }

    fn work(&self, path: &str, text: &str) {
        std::fs::write(self.agent.path.join(path), text).unwrap();
        self.store
            .checkpoint(&self.agent.id, "work", &identity())
            .unwrap();
    }
}

/// The agent's own uncommitted work stays as it was, and its own Git
/// directory gets the commit on top of what it had.
#[test]
fn the_branch_moves_and_the_agents_changes_stay() {
    let fx = fixture();
    let path = &fx.agent.path;
    let own = AgentGit::new(fx.tmp.path().join("own"));
    let sync = || fx.store.sync_agent_git(path, &fx.agent.branch, &own);
    sync().unwrap();
    std::fs::write(path.join("b.txt"), "mine\n").unwrap();
    std::fs::write(path.join("a.txt"), "accepted\n").unwrap();
    let old = fx.store.tip(path).unwrap();
    let new = fx.accept("a.txt", "accepted\n");
    assert_eq!(fx.store.tip(path).unwrap(), new);
    assert_eq!(git(path, &["status", "--porcelain"]), " M b.txt");
    sync().unwrap();
    let log = Command::new("git")
        .arg(format!("--git-dir={}", own.zone().dir.display()))
        .args(["log", "--format=%H"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(log.stdout).unwrap(),
        format!("{new}\n{old}\n")
    );
    let late = fx.store.advance(path, &fx.agent.branch, (&old, &new));
    assert!(late.is_err(), "{late:?}");
    assert_eq!(fx.store.tip(path).unwrap(), new);
    assert_eq!(git(path, &["status", "--porcelain"]), " M b.txt");
}

/// Only the marked commits are found, each with the one it is on.
#[test]
fn accepted_commits_are_told_from_work() {
    let fx = fixture();
    let start = fx.store.tip(&fx.agent.path).unwrap();
    fx.work("b.txt", "one\n");
    let work = fx.store.tip(&fx.agent.path).unwrap();
    let accepted = fx.accept("a.txt", "accepted\n");
    git(&fx.agent.path, &["reset", "--quiet", "--hard"]);
    fx.work("b.txt", "two\n");
    let tip = fx.store.tip(&fx.agent.path).unwrap();
    let found = fx.store.accepted_between(&start, &tip).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((&found[0].id, &found[0].parent), (&accepted, &work));
    assert_eq!(fx.store.accepted_between(&accepted, &tip).unwrap(), []);
    assert!(fx.store.same_files(&tip, &tip).unwrap());
    assert!(!fx.store.same_files(&work, &accepted).unwrap());
    assert_eq!(fx.store.on_the_way(&work, &tip).unwrap(), work);
}

/// An agent with nothing but accepted code can go away without a question;
/// one with work of its own can't.
#[test]
fn accepted_code_is_no_unmerged_work() {
    let fx = fixture();
    fx.accept("a.txt", "accepted\n");
    git(&fx.agent.path, &["reset", "--quiet", "--hard"]);
    assert!(fx.store.is_merged(&fx.agent));
    fx.work("b.txt", "mine\n");
    assert!(!fx.store.is_merged(&fx.agent));
    let refused = fx.store.remove(&fx.agent.id, false);
    assert!(matches!(refused, Err(WorktreeError::Unmerged(_))));
    // The user can bring it in by hand.
    let own = fx.store.common_dir().to_string_lossy();
    git(
        &fx.repo,
        &[
            "pull",
            "--quiet",
            "--no-rebase",
            "--no-edit",
            &own,
            &fx.agent.branch,
        ],
    );
    assert!(fx.store.is_merged(&fx.agent));
    fx.store.remove(&fx.agent.id, false).unwrap();
}
