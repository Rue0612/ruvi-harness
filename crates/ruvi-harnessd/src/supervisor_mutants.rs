//! `review/mutants`: mutation testing of an agent's reviewed work
//! (`docs/reviewer-design.md` §3), on demand from the review map.
//!
//! **Safest:** the broken code is built and run in its own scratch worktree
//! and build directory, never the agent's, in Zone C like the test proofs.
//! The daemon never writes into that worktree itself: tests run there and
//! could plant a link, so git writes each broken file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::Value;

use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_zone_c::{CommandConsole, ConsoleRun};
use crate::cartography::stubs::file_stubs;
use crate::git_reader::{BlobRead, ObjectId, ObjectReader, TreeListing};
use crate::mutation::run::{MutationTree, Phase, Source, run_mutation};
use crate::mutation::{Target, answer, plan_mutation};
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_proofs::{
    Builds, PROOF_RUN_TIMEOUT, PROOFS_DIR, ReviewProofsParams, RunSlot, crate_infos,
};
use crate::supervisor_proofs_cleanup::remove_proofs;
use crate::worktrees::WorktreeStore;

/// The scratch worktree of mutants, under the agent's proofs directory so
/// it is removed with it.
pub(crate) const MUTANT_DIR: &str = "mutant";
const MUTANT_TARGET_DIR: &str = "target-mutant";
/// Where the daemon writes a broken file before git takes it; no zone
/// mounts it.
const STAGING_FILE: &str = "mutant-staging";
/// Wall-clock limit of one command on a broken body. Shorter than a proof's:
/// the build is incremental and a broken body may loop.
const MUTANT_RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// Deadline of the parser helper for one file's bodies.
const STUBS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

struct ScratchTree<'a> {
    store: &'a WorktreeStore,
    dir: PathBuf,
    staging: PathBuf,
    head: &'a str,
    baseline: ZoneCCargo,
    mutant: ZoneCCargo,
}

impl MutationTree for ScratchTree<'_> {
    fn prepare(&self, broken: Option<(&str, &str)>) -> Result<(), String> {
        self.store
            .prepare_scratch(&self.dir, self.head, None)
            .and_then(|()| {
                broken.map_or(Ok(()), |(path, text)| {
                    self.store
                        .write_scratch(&self.dir, path, text, &self.staging)
                })
            })
            .map_err(|err| err.to_string())
    }

    fn cargo(&self, phase: Phase, args: &[String]) -> Result<ConsoleRun, String> {
        match phase {
            Phase::Baseline => self.baseline.run(args),
            Phase::Mutant => self.mutant.run(args),
        }
    }
}

impl Supervisor {
    /// Breaks the changed functions of the work `review/prepare` answered
    /// for, and answers `{ results, summary, errors }`.
    pub(crate) fn handle_review_mutants(&self, params: Value) -> RpcResult {
        let req: ReviewProofsParams = parse_params(params)?;
        let base =
            ObjectId::parse(&req.base).map_err(|e| (INVALID_PARAMS, format!("base: {e}")))?;
        let head =
            ObjectId::parse(&req.head).map_err(|e| (INVALID_PARAMS, format!("head: {e}")))?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        // Also checks that `id` names an agent, so it is safe in a path.
        let agent = store.get(&req.id).map_err(err_code(WORKTREE_ERROR))?;
        let dir = self.agents_dir(&store).join(&agent.id).join(PROOFS_DIR);
        let _slot = RunSlot::take(&dir.join(MUTANT_DIR)).ok_or_else(|| {
            (
                REVIEW_ERROR,
                format!("mutation testing of `{}` is already running", agent.id),
            )
        })?;
        let mut reader = self.shared_store_reader(&store);
        let base_tree = reader.tree_of(base).map_err(err_code(REVIEW_ERROR))?;
        let head_tree = reader.tree_of(head).map_err(err_code(REVIEW_ERROR))?;
        let [base_graph, head_graph] = self
            .graphs(&mut reader, [base_tree, head_tree])
            .map_err(|e| (REVIEW_ERROR, e))?;
        let listing = reader
            .list_tree(head_tree)
            .map_err(err_code(REVIEW_ERROR))?;
        let crates = crate_infos(&mut reader, &listing);
        let arch = base_graph.arch_diff(&head_graph);
        let targets = plan_mutation(&arch, &head_graph, &crates.keys().cloned().collect());
        let sources = self
            .sources(&mut reader, &listing, &targets)
            .map_err(|e| (REVIEW_ERROR, e))?;
        let _builds = Builds(vec![dir.join(MUTANT_TARGET_DIR)]);
        // Many builds, each of one small change.
        let console = |timeout| {
            let dirs = (MUTANT_DIR, MUTANT_TARGET_DIR);
            let cargo = self.zone_cargo(&agent.id, &dir, dirs, timeout)?;
            Ok(ZoneCCargo {
                incremental: true,
                ..cargo
            })
        };
        let tree = ScratchTree {
            store: &store,
            dir: dir.join(MUTANT_DIR),
            staging: dir.join(STAGING_FILE),
            head: head.as_str(),
            baseline: console(PROOF_RUN_TIMEOUT)?,
            mutant: console(MUTANT_RUN_TIMEOUT)?,
        };
        let limit = self.config.max_mutated_functions;
        let report = run_mutation(&targets, &sources, &crates, &tree, limit);
        if store.get(&agent.id).is_err() {
            let _ = remove_proofs(&store, &dir);
        }
        serde_json::to_value(answer(report, &targets, limit))
            .map_err(|e| (REVIEW_ERROR, e.to_string()))
    }

    /// The text and breakable bodies of each file that holds a target.
    fn sources(
        &self,
        reader: &mut impl ObjectReader,
        listing: &TreeListing,
        targets: &[Target],
    ) -> Result<BTreeMap<String, Source>, String> {
        let sandbox = self.indexer_sandbox()?;
        let paths: BTreeSet<&str> = targets.iter().map(|t| t.key.path.as_str()).collect();
        let mut sources = BTreeMap::new();
        for file in &listing.files {
            if !paths.contains(file.path.as_str()) {
                continue;
            }
            let Ok(BlobRead::Bytes(bytes)) = reader.read_blob(file.blob) else {
                continue;
            };
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            let functions = file_stubs(sandbox.stubs_command(), &text, STUBS_TIMEOUT);
            sources.insert(file.path.clone(), Source { text, functions });
        }
        Ok(sources)
    }
}
