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
use crate::supervisor_proof_runs::RunSlot;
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

struct ScratchTree<'a> {
    store: &'a WorktreeStore,
    dir: PathBuf,
    staging: PathBuf,
    old: &'a str,
    new: &'a str,
    /// The first build starts from nothing.
    first: ZoneCCargo,
    later: ZoneCCargo,
    built: Cell<bool>,
}

impl ProvingTree for ScratchTree<'_> {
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
            .map_err(|err| err.to_string())
    }

    fn cargo(&self, args: &[String]) -> Result<ConsoleRun, String> {
        if self.built.replace(true) {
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
        let slot = RunSlot::take_for(&dir.join(FINDING_DIR), req.run.as_deref());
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
            built: Cell::new(false),
        };
        let (results, errors) = prove(&claims, &crates, &tree);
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
