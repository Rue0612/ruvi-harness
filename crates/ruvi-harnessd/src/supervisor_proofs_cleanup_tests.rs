//! The proof copies of an agent go when its worktree goes, on real git
//! repositories.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::config::HarnessConfig;
use crate::supervisor::Supervisor;
use crate::supervisor_proof_runs::RunSlot;
use crate::supervisor_proofs::{HEAD_DIR, PROOFS_DIR, RED_DIR};
use crate::worktrees::WorktreeStore;

/// A build directory the proofs leave next to the scratch worktrees.
const TARGET_DIR: &str = "target-red";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A daemon over a one-commit repository.
struct Fixture {
    _tmp: tempfile::TempDir,
    sup: Supervisor,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        // Canonical paths, so they compare equal to what git reports (the
        // temporary folder of macOS is behind a symlink).
        let root = tmp.path().canonicalize().unwrap();
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(repo.join("lib.rs"), "pub fn v() {}\n").unwrap();
        git(&repo, &["add", "lib.rs"]);
        git(&repo, &["commit", "--quiet", "-m", "init"]);
        let sup = Supervisor::with_config(root.join("data"), HarnessConfig::default());
        Self {
            _tmp: tmp,
            sup,
            repo,
        }
    }

    fn store(&self) -> WorktreeStore {
        WorktreeStore::open(&self.repo, self.sup.collective.data_dir()).unwrap()
    }

    fn call(&self, method: &str, params: &Value) -> Value {
        let answer = self
            .sup
            .handle_request(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
            )
            .unwrap();
        assert!(answer.get("error").is_none(), "{answer}");
        answer["result"].clone()
    }

    /// A new agent worktree with both proof copies and a build directory,
    /// as a `review/proofs` run leaves them. Answers its id and proofs dir.
    fn agent_with_proofs(&self, agent: &str) -> (String, PathBuf) {
        let made = self.call(
            "worktree/new",
            &json!({ "repoPath": self.repo, "agent": agent }),
        );
        let id = made["worktree"]["id"].as_str().unwrap().to_owned();
        let store = self.store();
        let dir = self.sup.agents_dir(&store).join(&id).join(PROOFS_DIR);
        for side in [RED_DIR, HEAD_DIR] {
            store
                .prepare_scratch(&dir.join(side), &store.head().unwrap(), None)
                .unwrap();
        }
        std::fs::create_dir_all(dir.join(TARGET_DIR)).unwrap();
        std::fs::write(dir.join(TARGET_DIR).join("test-bin"), "built").unwrap();
        (id, dir)
    }

    fn remove(&self, id: &str) -> Value {
        self.call(
            "worktree/remove",
            &json!({ "repoPath": self.repo, "id": id, "discard": true }),
        )
    }

    /// The paths git still records as worktrees.
    fn recorded(&self) -> String {
        git(
            self.store().common_dir(),
            &["worktree", "list", "--porcelain"],
        )
    }
}

/// Removing an agent's worktree removes its two copies, git's records of
/// them and the build directory, and leaves the user's repository and
/// another agent's copies alone.
#[test]
fn removing_a_worktree_removes_its_proof_copies() {
    let fx = Fixture::new();
    let (gone, gone_dir) = fx.agent_with_proofs("alpha");
    let (_kept, kept_dir) = fx.agent_with_proofs("bravo");

    let removed = fx.remove(&gone);

    assert_eq!(removed["proofsKept"], json!([]));
    assert!(!gone_dir.exists());
    assert!(
        !fx.recorded()
            .contains(&gone_dir.to_string_lossy().into_owned())
    );
    assert!(kept_dir.join(RED_DIR).join("lib.rs").exists());
    assert!(kept_dir.join(TARGET_DIR).exists());
    assert!(fx.repo.join("lib.rs").exists());
}

/// A removal while the agent's proofs run leaves their copies alone, so a
/// run never loses its tree under it; once the run ends a sweep removes
/// them.
#[test]
fn running_proofs_keep_their_copies_until_they_end() {
    let fx = Fixture::new();
    let (id, dir) = fx.agent_with_proofs("charlie");
    let slot = RunSlot::take(&dir).unwrap();

    fx.remove(&id);
    assert!(dir.join(HEAD_DIR).join("lib.rs").exists());

    drop(slot);
    assert_eq!(fx.sup.sweep_proofs(&fx.store()), Vec::<String>::new());
    assert!(!dir.exists());
}

/// Another project's agent with the same id has its own place, so its proofs
/// don't wait for these.
#[test]
fn agents_with_one_id_in_two_projects_run_apart() {
    let (one, two) = (Fixture::new(), Fixture::new());
    let (id, dir) = one.agent_with_proofs("echo");
    let (same_id, other_dir) = two.agent_with_proofs("echo");
    assert_eq!(id, same_id);

    let _running = RunSlot::take(&dir).unwrap();

    assert!(RunSlot::take(&dir).is_none());
    assert!(RunSlot::take(&other_dir).is_some());
}

/// Copies left by agents removed before this cleanup existed go at the
/// next sweep (`worktree/remove` or `worktree/pruneFinished`).
#[test]
fn copies_of_agents_removed_earlier_are_swept() {
    let fx = Fixture::new();
    let (id, dir) = fx.agent_with_proofs("delta");
    // The old removal: the worktree only, its copies left behind.
    fx.store().remove(&id, true).unwrap();
    assert!(dir.exists());

    assert_eq!(fx.sup.sweep_proofs(&fx.store()), Vec::<String>::new());

    assert!(!dir.exists());
    assert!(!fx.recorded().contains(&dir.to_string_lossy().into_owned()));
}

/// A removal that stopped halfway (one copy gone, the other's directory
/// deleted by hand while git still records it) is finished by the next
/// sweep.
#[test]
fn a_removal_that_stopped_halfway_is_finished_later() {
    let fx = Fixture::new();
    let (id, dir) = fx.agent_with_proofs("echo");
    let store = fx.store();
    store.remove_scratch(&dir.join(RED_DIR)).unwrap();
    std::fs::remove_dir_all(dir.join(HEAD_DIR)).unwrap();
    store.remove(&id, true).unwrap();

    assert_eq!(fx.sup.sweep_proofs(&store), Vec::<String>::new());

    assert!(!dir.exists());
    assert!(!fx.recorded().contains(&dir.to_string_lossy().into_owned()));
}

/// A link where a copy should be is removed as a link: what it points to,
/// here another agent's worktree and a folder outside the data directory,
/// is never touched.
#[cfg(unix)]
#[test]
fn links_are_removed_never_followed() {
    let fx = Fixture::new();
    let (id, dir) = fx.agent_with_proofs("foxtrot");
    let made = fx.call(
        "worktree/new",
        &json!({ "repoPath": fx.repo, "agent": "golf" }),
    );
    let other = PathBuf::from(made["worktree"]["path"].as_str().unwrap());
    fx.store().remove_scratch(&dir.join(RED_DIR)).unwrap();
    std::os::unix::fs::symlink(&other, dir.join(RED_DIR)).unwrap();
    let outside = fx.repo.parent().unwrap().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), "mine").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join(TARGET_DIR).join("link")).unwrap();

    fx.remove(&id);

    assert!(!dir.exists());
    assert!(other.join("lib.rs").exists());
    assert!(
        fx.recorded()
            .contains(&other.to_string_lossy().into_owned())
    );
    assert!(outside.join("keep.txt").exists());
}
