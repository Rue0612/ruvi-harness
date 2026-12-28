//! Which worktrees go by themselves, on a real git repository.

use std::path::{Path, PathBuf};
use std::process::Command;

use collective::plan::Plan;
use collective::team::Team;
use serde_json::json;

use crate::chats::ChatKey;
use crate::config::HarnessConfig;
use crate::supervisor::Supervisor;
use crate::supervisor_proofs::PROOFS_DIR;
use crate::team_goals::NewGoal;
use crate::worktrees::WorktreeStore;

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

fn git(dir: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    sup: Supervisor,
    store: WorktreeStore,
}

/// An agent's worktree.
struct Made {
    id: String,
    path: PathBuf,
}

impl Made {
    /// The agent changes a file, and the harness commits it.
    fn work(&self) -> String {
        std::fs::write(self.path.join("lib.rs"), "pub fn w() {}\n").unwrap();
        git(&self.path, &["commit", "--quiet", "-am", "work"]);
        git(&self.path, &["rev-parse", "HEAD"])
    }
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
        std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "init"]);
        let sup = Supervisor::with_config(root.join("data"), HarnessConfig::default());
        let store = WorktreeStore::open(&repo, sup.collective.data_dir()).unwrap();
        Self {
            _tmp: tmp,
            sup,
            store,
        }
    }

    fn worktree(&self) -> Made {
        let made = self.store.create("claude").unwrap();
        Made {
            id: made.id,
            path: made.path,
        }
    }

    fn key(&self, made: &Made) -> ChatKey {
        ChatKey::new(self.store.repo_root(), &made.id).unwrap()
    }

    /// The worktree of an agent that ended, with its chat.
    fn agent(&self, last_used: u64) -> Made {
        let made = self.worktree();
        let chat = json!({ "id": made.id, "backend": "claude", "sessionId": "s",
            "title": "Do it", "lastUsed": last_used });
        let hold = self.sup.chats.hold(&self.key(&made)).unwrap();
        let chat = serde_json::from_value(chat).unwrap();
        self.sup.chats.store(&hold, &chat).unwrap();
        made
    }

    /// The user is done with the reviews up to `commit`.
    fn reviewed(&self, made: &Made, commit: &str) {
        let key = self.key(made);
        let done = Some(commit.to_owned());
        self.sup
            .chats
            .change(&key, |chat| chat.reviewed = done)
            .unwrap();
    }

    /// Cleans every worktree that may go.
    fn clean(&self) -> Vec<String> {
        self.sup.clean_worktrees(&self.store, 0)
    }

    fn assert_stays(&self, made: &Made) {
        assert_eq!(self.clean(), Vec::<String>::new());
        assert!(made.path.join("lib.rs").exists());
    }
}

#[test]
fn those_used_longest_ago_go_above_the_limit() {
    let fx = Fixture::new();
    let (newest, oldest, middle) = (fx.agent(30), fx.agent(10), fx.agent(20));
    let cleaned = fx.sup.clean_worktrees(&fx.store, 1);
    assert_eq!(cleaned, [oldest.id, middle.id]);
    assert!(newest.path.exists() && !oldest.path.exists() && !middle.path.exists());
    assert_eq!(fx.store.list().unwrap().len(), 1, "no branch is left");
}

/// Work the user is done with is nowhere else when they rejected it or a file
/// was left to merge by hand.
#[test]
fn reviewed_work_stays_on_its_branch() {
    let fx = Fixture::new();
    let agent = fx.agent(1);
    let tip = agent.work();
    fx.reviewed(&agent, &tip);
    assert_eq!(fx.clean(), std::slice::from_ref(&agent.id));
    assert!(!agent.path.exists());

    let head = || Ok("HEAD".to_owned());
    let (again, remade) = fx.store.get_or_remake(&agent.id, head).unwrap();
    assert!(remade);
    assert_eq!(fx.store.tip(&again.path).unwrap(), tip);
}

#[test]
fn work_that_waits_for_a_review_stays() {
    let fx = Fixture::new();
    let agent = fx.agent(1);
    let first = agent.work();
    fx.assert_stays(&agent);

    fx.reviewed(&agent, &first);
    std::fs::write(agent.path.join("lib.rs"), "pub fn x() {}\n").unwrap();
    fx.assert_stays(&agent);
    git(&agent.path, &["commit", "--quiet", "-am", "more"]);
    fx.assert_stays(&agent);
}

#[test]
fn a_new_file_in_no_commit_stays() {
    let fx = Fixture::new();
    let agent = fx.agent(1);
    std::fs::write(agent.path.join("new.rs"), "\n").unwrap();
    fx.assert_stays(&agent);
}

#[test]
fn the_worktree_of_a_running_agent_stays() {
    let fx = Fixture::new();
    let agent = fx.agent(1);
    let _running = fx.sup.chats.hold(&fx.key(&agent)).unwrap();
    fx.assert_stays(&agent);
}

/// A message to the agent waits for the check, and is not refused.
#[test]
fn a_chat_can_be_taken_right_after_a_check() {
    let fx = Fixture::new();
    let agent = fx.agent(1);
    let key = fx.key(&agent);
    let (checking, checked) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let check = |_: &_, _| checking.send(()).unwrap();
            fx.sup.if_finished(&fx.store, &agent.id, check).unwrap();
        });
        checked.recv().unwrap();
        fx.sup.chats.hold(&key).unwrap();
    });
}

/// It closed until the user or another agent answers.
#[test]
fn the_worktree_of_an_agent_with_a_task_stays() {
    let fx = Fixture::new();
    let agent = fx.agent(1);
    let goal = NewGoal {
        repo_root: fx.store.repo_root().to_owned(),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(PLAN).unwrap()).unwrap(),
        max_tokens: None,
        area: None,
    };
    let goal = fx.sup.goals.add(goal).unwrap();
    fx.sup.goals.change(&goal, |goal| {
        goal.team.start(TASK, &agent.id).unwrap();
        goal.team.park(TASK, &agent.id);
    });
    fx.assert_stays(&agent);
}

/// The daemon never ends in the middle of a removal, and once it ends none
/// starts (decision `0074`).
#[test]
fn the_daemon_ends_before_or_after_a_removal() {
    let fx = Fixture::new();
    let (first, second) = (fx.agent(1), fx.agent(2));
    let (_ruvi, _) = fx.sup.attach().unwrap();
    assert!(fx.sup.life.retire(false));
    let waited = std::thread::scope(|scope| {
        let cleans = scope.spawn(|| fx.sup.clean_worktrees(&fx.store, 1));
        let mut waited = false;
        while !cleans.is_finished() {
            waited |= fx.sup.life.waiting_for(&fx.sup) == Some(1);
        }
        assert_eq!(cleans.join().unwrap(), std::slice::from_ref(&first.id));
        waited
    });
    assert!(waited, "nothing kept the daemon");
    assert_eq!(fx.sup.life.waiting_for(&fx.sup), Some(0));

    fx.sup.life.stop();
    fx.assert_stays(&second);
}

#[test]
fn a_worktree_the_user_locked_stays() {
    let fx = Fixture::new();
    let agent = fx.agent(1);
    let path = agent.path.to_str().unwrap();
    git(fx.store.common_dir(), &["worktree", "lock", "--", path]);
    fx.assert_stays(&agent);
}

/// `:harness new` makes one for the user, who may keep notes there.
#[test]
fn ignored_files_keep_a_worktree_with_no_chat() {
    let fx = Fixture::new();
    let mine = fx.worktree();
    std::fs::write(mine.path.join("notes.log"), "mine\n").unwrap();
    fx.assert_stays(&mine);

    let agent = fx.agent(1);
    std::fs::write(agent.path.join("run.log"), "\n").unwrap();
    std::fs::remove_file(mine.path.join("notes.log")).unwrap();
    let mut cleaned = fx.clean();
    cleaned.sort();
    assert_eq!(cleaned, [mine.id, agent.id]);
}

/// The limit counts the test builds too, which are most of it.
#[test]
fn room_is_made_from_finished_worktrees_only() {
    const LIMIT: u64 = 1 << 20;
    let mut fx = Fixture::new();
    let limited = HarnessConfig {
        max_disk_bytes: LIMIT,
        ..HarnessConfig::default()
    };
    fx.sup = Supervisor::with_config(fx.sup.collective.data_dir(), limited);
    let (newer, older, working) = (fx.agent(20), fx.agent(10), fx.agent(1));
    working.work();
    fx.sup.make_room(&fx.store).unwrap();
    assert!(older.path.exists(), "there is room");

    let agents = fx.sup.agents_dir(&fx.store);
    let build = |agent: &Made| {
        let dir = agents.join(&agent.id).join(PROOFS_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("build"), vec![1; usize::try_from(LIMIT).unwrap()]).unwrap();
    };
    build(&older);
    fx.sup.make_room(&fx.store).unwrap();
    assert!(!older.path.exists() && newer.path.exists());

    build(&working);
    let (_, why) = fx.sup.make_room(&fx.store).unwrap_err();
    assert!(why.contains("the limit is 0.0 GiB"), "{why}");
    assert!(!newer.path.exists() && working.path.exists());
}

/// Nothing says that the disk is full, so nothing goes for it.
#[test]
fn what_other_projects_use_must_be_known_before_anything_is_removed() {
    let fx = Fixture::new();
    let finished = [fx.agent(20), fx.agent(10)];
    let told = fx.sup.shared.path().join("disk");
    std::fs::create_dir_all(&told).unwrap();
    std::fs::write(told.join("other.bytes"), "").unwrap();
    let (_, why) = fx.sup.make_room(&fx.store).unwrap_err();
    assert!(why.contains("other.bytes"), "{why}");
    assert!(finished.iter().all(|made| made.path.exists()));

    // They alone take more than the limit.
    std::fs::write(told.join("other.bytes"), u64::MAX.to_string()).unwrap();
    let (_, why) = fx.sup.make_room(&fx.store).unwrap_err();
    assert!(why.contains("in other projects"), "{why}");
    assert!(finished.iter().all(|made| made.path.exists()));
}

/// Neither a new agent nor an old chat whose worktree is gone gets one, and
/// the refusal says what to do.
#[test]
fn no_worktree_is_made_above_the_disk_limit() {
    let mut fx = Fixture::new();
    let (config, problem) = HarnessConfig::from_value(&json!({
        "max_disk_bytes": 0,
        "agents": { "claude": { "kind": "driver", "command": ["/bin/true"] } },
    }));
    assert_eq!(problem, None);
    fx.sup = Supervisor::with_config(fx.sup.collective.data_dir(), config);
    let old = fx.agent(1);
    fx.store.remove(&old.id, false).unwrap();

    let repo = fx.store.repo_root();
    let new = json!({ "repoPath": repo, "backend": "claude" });
    let (_, why) = fx.sup.handle_agent_start(new).unwrap_err();
    assert!(why.contains("raise `max_disk_bytes`"), "{why}");
    let again = json!({ "repoPath": repo, "id": old.id });
    let (_, why) = fx.sup.handle_chat_continue(again).unwrap_err();
    assert!(why.contains("raise `max_disk_bytes`"), "{why}");
    // A review that asks the agent for its words goes on with the chat too.
    let node = json!({ "id": "summary", "title": "Walkthrough", "path": null });
    let words = json!({
        "repoPath": repo, "id": old.id, "base": "b", "head": "h", "nodes": [node],
    });
    let (_, why) = fx.sup.handle_review_words(words).unwrap_err();
    assert!(why.contains("raise `max_disk_bytes`"), "{why}");
    assert_eq!(fx.store.list().unwrap().len(), 0);
    assert!(fx.sup.chats.load(&fx.key(&old)).is_ok(), "the chat stays");
}
