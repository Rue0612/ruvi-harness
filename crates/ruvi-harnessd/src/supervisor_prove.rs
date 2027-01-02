//! `review/prove`: runs the tests that an AI wrote for the problems it found
//! (`docs/reviewer-design.md` §5).
//!
//! **Safest:** the test is hostile code. It is built and run in Zone C, in a
//! scratch worktree and a build directory of its own, never the agent's nor
//! those of the review's proofs. The harness picks its file. What it says
//! accepts and rejects nothing.

use std::cell::Cell;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_zone_c::{CommandConsole, ConsoleRun};
use crate::git_reader::{BlobRead, ObjectReader, TreeListing};
use crate::search::prove::{Claim, ProvingTree, Side, prove};
use crate::search::{MAX_FINDINGS, MAX_TEST_BYTES};
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_mutants::MUTANT_RUN_TIMEOUT;
use crate::supervisor_proofs::{
    Builds, PROOF_RUN_TIMEOUT, PROOFS_DIR, ReviewProofsParams, crate_infos,
};
use crate::supervisor_proofs_cleanup::remove_proofs;
use crate::worktrees::WorktreeStore;

/// The scratch worktree of these tests, under the agent's proofs directory so
/// it is removed with it.
pub(crate) const FINDING_DIR: &str = "finding";
const FINDING_TARGET_DIR: &str = "target-finding";
/// Where the daemon writes a file before git takes it; no zone mounts it.
const STAGING_FILE: &str = "finding-staging";

#[derive(Deserialize)]
struct Tests {
    tests: Vec<Test>,
}

#[derive(Deserialize)]
struct Test {
    /// The file of the problem.
    path: String,
    /// The statements that show it.
    test: String,
}

struct ScratchTree<'a, C = ZoneCCargo> {
    store: &'a WorktreeStore,
    dir: PathBuf,
    staging: PathBuf,
    old: &'a str,
    new: &'a str,
    /// The first build on each side starts from a different commit.
    first: C,
    later: C,
    side: Cell<Side>,
    built_old: Cell<bool>,
    built_new: Cell<bool>,
}

impl<C: CommandConsole> ProvingTree for ScratchTree<'_, C> {
    fn prepare(&self, side: Side, path: &str, text: &str) -> Result<(), String> {
        let commit = match side {
            Side::Old => self.old,
            Side::New => self.new,
        };
        self.store
            .prepare_scratch(&self.dir, commit, None)
            .and_then(|()| {
                self.store
                    .write_scratch(&self.dir, path, text, &self.staging)
            })
            .map_err(|err| err.to_string())?;
        self.side.set(side);
        Ok(())
    }

    fn cargo(&self, args: &[String]) -> Result<ConsoleRun, String> {
        let built = match self.side.get() {
            Side::Old => &self.built_old,
            Side::New => &self.built_new,
        };
        if built.replace(true) {
            self.later.run(args)
        } else {
            self.first.run(args)
        }
    }
}

impl Supervisor {
    /// Answers `{ results: [{ outcome, failed }], errors }`, a result for each
    /// of `tests`, on the work `review/prepare` answered for.
    pub(crate) fn handle_review_prove(&self, params: Value) -> RpcResult {
        let Tests { tests } = parse_params(params.clone())?;
        let req: ReviewProofsParams = parse_params(params)?;
        let too_long = tests.iter().any(|test| test.test.len() > MAX_TEST_BYTES);
        if tests.len() > MAX_FINDINGS || too_long {
            return Err((INVALID_PARAMS, "too many tests, or too long".to_owned()));
        }
        let [base, head] = req.commits()?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        // Also checks that `id` names an agent, so it is safe in a path.
        let agent = store.get(&req.id).map_err(err_code(WORKTREE_ERROR))?;
        let dir = self.agents_dir(&store).join(&agent.id).join(PROOFS_DIR);
        let slot = self.take_run(&dir.join(FINDING_DIR), req.run.as_deref());
        let slot = slot.ok_or_else(|| {
            let why = format!("tests of problems in `{}` already run", agent.id);
            (REVIEW_ERROR, why)
        })?;
        let mut reader = self.shared_store_reader(&store);
        let mut tree = |commit| {
            let tree = reader.tree_of(commit)?;
            reader.list_tree(tree)
        };
        let old = tree(base).map_err(err_code(REVIEW_ERROR))?;
        let new = tree(head).map_err(err_code(REVIEW_ERROR))?;
        let mut claims = Vec::new();
        for Test { path, test } in tests {
            // Only a file of either tree: the path can't leave them. One that
            // the change deletes has no code to test, and stops no other test.
            let [old, new] = [&old, &new].map(|tree| text_at(&mut reader, tree, &path));
            if old.is_none() && new.is_none() {
                return Err((INVALID_PARAMS, format!("no text at {path}")));
            }
            claims.push(Claim {
                path,
                test,
                old,
                new,
            });
        }
        let crates = crate_infos(&mut reader, &new);
        let secrets = self.project_secrets(&store, &agent.id)?;
        let _builds = Builds(vec![dir.join(FINDING_TARGET_DIR)]);
        let console = |timeout| {
            let dirs = (FINDING_DIR, FINDING_TARGET_DIR);
            let cargo = self.zone_cargo(&agent.id, &dir, dirs, (timeout, slot.stop()))?;
            Ok(ZoneCCargo {
                incremental: true,
                ..cargo
            })
        };
        let tree = ScratchTree {
            store: &store,
            dir: dir.join(FINDING_DIR),
            staging: dir.join(STAGING_FILE),
            old: base.as_str(),
            new: head.as_str(),
            first: console(PROOF_RUN_TIMEOUT)?,
            later: console(MUTANT_RUN_TIMEOUT)?,
            side: Cell::new(Side::New),
            built_old: Cell::new(false),
            built_new: Cell::new(false),
        };
        let (results, errors) = prove(&claims, &crates, &tree, &secrets);
        if store.get(&agent.id).is_err() {
            let _ = remove_proofs(&store, &dir);
        }
        slot.check()?;
        Ok(json!({ "results": results, "errors": errors }))
    }
}

/// The text at `path` in the tree `listing`.
fn text_at(reader: &mut impl ObjectReader, listing: &TreeListing, path: &str) -> Option<String> {
    let file = listing.files.iter().find(|file| file.path == path)?;
    match reader.read_blob(file.blob) {
        Ok(BlobRead::Bytes(bytes)) => String::from_utf8(bytes).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::*;

    #[derive(Debug)]
    struct RecordingConsole {
        timeout: Duration,
        recorded: Arc<Mutex<Vec<Duration>>>,
    }

    impl CommandConsole for RecordingConsole {
        fn run(&self, _args: &[String]) -> Result<ConsoleRun, String> {
            self.recorded.lock().expect("lock").push(self.timeout);
            Ok(ConsoleRun::default())
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run git");
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[test]
    fn scratch_tree_uses_proof_timeout_once_per_side() {
        let repo_dir = tempfile::tempdir().expect("repo dir");
        let data_dir = tempfile::tempdir().expect("data dir");
        let repo = repo_dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        fs::write(repo.join("lib.rs"), "pub fn x() -> u32 { 1 }\n").expect("write base");
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "--no-verify", "-m", "base"]);
        let base = git(repo, &["rev-parse", "HEAD"]);

        fs::write(repo.join("lib.rs"), "pub fn x() -> u32 { 2 }\n").expect("write head");
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "--no-verify", "-m", "head"]);
        let head = git(repo, &["rev-parse", "HEAD"]);

        let store = WorktreeStore::open(repo, data_dir.path()).expect("open store");
        let proofs_dir = data_dir.path().join("proofs");
        fs::create_dir_all(&proofs_dir).expect("proofs dir");

        let recorded = Arc::new(Mutex::new(Vec::new()));
        let tree = ScratchTree {
            store: &store,
            dir: proofs_dir.join(FINDING_DIR),
            staging: proofs_dir.join(STAGING_FILE),
            old: &base,
            new: &head,
            first: RecordingConsole {
                timeout: PROOF_RUN_TIMEOUT,
                recorded: Arc::clone(&recorded),
            },
            later: RecordingConsole {
                timeout: MUTANT_RUN_TIMEOUT,
                recorded: Arc::clone(&recorded),
            },
            side: Cell::new(Side::New),
            built_old: Cell::new(false),
            built_new: Cell::new(false),
        };

        for side in [Side::New, Side::New, Side::Old, Side::Old] {
            tree.prepare(side, "lib.rs", "pub fn x() -> u32 { 0 }\n")
                .expect("prepare");
            tree.cargo(&[]).expect("first run");
            tree.cargo(&[]).expect("second run");
        }

        assert_eq!(
            *recorded.lock().expect("lock"),
            vec![
                PROOF_RUN_TIMEOUT,
                MUTANT_RUN_TIMEOUT,
                MUTANT_RUN_TIMEOUT,
                MUTANT_RUN_TIMEOUT,
                PROOF_RUN_TIMEOUT,
                MUTANT_RUN_TIMEOUT,
                MUTANT_RUN_TIMEOUT,
                MUTANT_RUN_TIMEOUT,
            ]
        );
    }
}
