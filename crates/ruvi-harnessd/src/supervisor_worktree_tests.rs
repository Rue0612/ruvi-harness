//! Removing the worktree of an agent that still needs it, on a real git
//! repository.

use std::path::{Path, PathBuf};
use std::process::Command;

use collective::plan::Plan;
use collective::team::Team;
use serde_json::{Value, json};

use crate::chats::ChatKey;
use crate::config::HarnessConfig;
use crate::supervisor::Supervisor;
use crate::team_goals::{Goal, NewGoal};
use crate::worktrees::{WorktreeStore, format_pid_lock_reason};

const TASK: &str = "edit";
const PLAN: &str = r#"
goal = "Change it"
[[task]]
id = "edit"
goal = "Edit it"
size = "small"
owns = ["lib.rs"]
[task.test]
file = "tests/edit.rs"
name = "it_works"
code = "fn it_works() {}"
"#;
/// More than any process id Linux gives out.
const DEAD_PID: u32 = 2_000_000_000;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .output()
        .unwrap();
    let problem = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{problem}");
}

/// A daemon, and the worktree of an agent that did not change anything.
struct Fixture {
    _tmp: tempfile::TempDir,
    sup: Supervisor,
    repo: PathBuf,
    id: String,
    worktree: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        // Git reports paths without links, and macOS has one here.
        let root = tmp.path().canonicalize().unwrap();
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(repo.join("lib.rs"), "pub fn v() {}\n").unwrap();
        git(&repo, &["add", "lib.rs"]);
        git(&repo, &["commit", "--quiet", "-m", "init"]);
        let sup = Supervisor::with_config(root.join("data"), HarnessConfig::default());
        let store = WorktreeStore::open(&repo, sup.collective.data_dir()).unwrap();
        let made = store.create("claude").unwrap();
        Self {
            _tmp: tmp,
            sup,
            repo,
            id: made.id,
            worktree: made.path,
        }
    }

    fn call(&self, method: &str, discard: bool) -> Result<Value, String> {
        let params = json!({ "repoPath": self.repo, "id": self.id, "discard": discard });
        let call = json!({ "id": 1, "method": method, "params": params });
        let answer = self.sup.handle_request(&call).unwrap();
        match &answer["error"]["message"] {
            Value::String(problem) => Err(problem.clone()),
            _ => Ok(answer["result"].clone()),
        }
    }

    fn remove(&self, discard: bool) -> Result<(), String> {
        self.call("worktree/remove", discard).map(drop)
    }

    fn save_chat(&self) {
        let key = ChatKey::new(&self.repo, &self.id).unwrap();
        let chat = json!({ "id": self.id, "backend": "claude", "sessionId": "s", "lastUsed": 1 });
        let chat = serde_json::from_value(chat).unwrap();
        let hold = self.sup.chats.hold(&key).unwrap();
        self.sup.chats.store(&hold, &chat).unwrap();
    }

    /// Neither `:harness remove` nor `:harness discard` works, and both say
    /// `why`.
    fn assert_kept(&self, why: &str) {
        for discard in [false, true] {
            let problem = self.remove(discard).unwrap_err();
            assert!(problem.contains(why), "{problem}");
            assert!(self.worktree.join("lib.rs").exists());
        }
    }

    fn lock(&self, reason: &str) {
        let path = self.worktree.to_str().unwrap();
        git(
            &self.repo,
            &["worktree", "lock", "--reason", reason, "--", path],
        );
    }
}

#[test]
fn the_worktree_of_a_running_agent_stays() {
    let fx = Fixture::new();
    let key = ChatKey::new(&fx.repo, &fx.id).unwrap();
    // What an agent has from before it starts until it ended.
    let hold = fx.sup.chats.hold(&key).unwrap();
    fx.assert_kept(&format!(":harness stop {}", fx.id));

    drop(hold);
    fx.remove(false).unwrap();
    assert!(!fx.worktree.exists());
}

/// An agent of a team closes while it waits, for example for your answer.
#[test]
fn the_worktree_of_a_closed_agent_with_a_task_stays() {
    let fx = Fixture::new();
    let goal = fx
        .sup
        .goals
        .add(NewGoal {
            repo_root: fx.repo.clone(),
            backend: "claude".to_owned(),
            team: Team::new(Plan::from_toml(PLAN).unwrap()).unwrap(),
            max_tokens: None,
            area: None,
        })
        .unwrap();
    fx.sup.goals.change(&goal, |goal| {
        goal.team.start(TASK, &fx.id).unwrap();
        goal.team.park(TASK, &fx.id);
    });
    fx.assert_kept("Change it");

    fx.sup.goals.change(&goal, Goal::stop);
    fx.remove(false).unwrap();
}

#[test]
fn a_lock_left_by_a_daemon_that_died_does_not_keep_the_worktree() {
    let fx = Fixture::new();
    fx.lock(&format_pid_lock_reason(DEAD_PID));
    fx.remove(false).unwrap();
}

#[test]
fn a_lock_of_the_user_keeps_the_worktree() {
    let fx = Fixture::new();
    fx.lock("mine");
    fx.assert_kept("mine");
}

/// A chat opens where its agent will work, before there is anything there.
#[test]
fn a_chat_has_a_place_without_its_worktree() {
    let fx = Fixture::new();
    let place = |fx: &Fixture| fx.call("chat/place", false).unwrap()["worktree"].clone();
    assert_eq!(place(&fx), json!(fx.worktree));
    assert!(fx.worktree.join("lib.rs").exists());

    fx.remove(false).unwrap();
    fx.call("chat/place", false).unwrap_err();
    assert!(!fx.worktree.exists(), "an id with no chat gets no place");
    fx.save_chat();
    assert_eq!(place(&fx), json!(fx.worktree));
    assert!(fx.worktree.read_dir().unwrap().next().is_none());

    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let head = || Ok("HEAD".to_owned());
    let (made, remade) = store.get_or_remake(&fx.id, head).unwrap();
    assert!(remade && made.path == fx.worktree);
    assert!(fx.worktree.join("lib.rs").exists());
}

#[test]
fn deleting_a_chat_leaves_no_empty_place() {
    let fx = Fixture::new();
    fx.save_chat();
    fx.remove(false).unwrap();
    fx.call("chat/place", false).unwrap();
    fx.call("chat/delete", false).unwrap();
    assert!(!fx.worktree.exists());

    // One with files stays.
    let fx = Fixture::new();
    fx.save_chat();
    fx.call("chat/delete", false).unwrap();
    assert!(fx.worktree.join("lib.rs").exists());
}
