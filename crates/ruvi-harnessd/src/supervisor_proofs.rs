//! `review/proofs`: Red→Green test proofs and the three gates for an agent's
//! reviewed work (`docs/test-proofs-design.md`), as review map nodes the
//! plugin adds to the walkthrough with `ui/flow/update`.
//!
//! Tests run on two scratch worktrees under the daemon's data directory,
//! never the agent's: `red` (base code with the head's test files) and
//! `head`. **Safest:** each has its own `CARGO_TARGET_DIR` the agent never
//! mounts, so an agent cannot plant a test binary that cargo would reuse.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use collective::cartography::arch_diff::ArchDiff;
use collective::cartography::graph::SymbolGraph;
use ruvi_harness_sandbox::ZoneLauncher;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_zone_c::{CommandConsole, ConsoleRun, ZoneCCommand};
use crate::agents::AGENTS_DIR;
use crate::git_reader::{BlobRead, GitReader, ObjectId, TreeListing};
use crate::proofs::run::{CrateInfo, ProofConsole, ProofReport, Side, package_name, run_proofs};
use crate::proofs::{TestNode, gate_node, plan_proofs, proof_node, proof_record, test_groups};
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::supervisor_proofs_cleanup::remove_proofs;
use crate::walkthrough::Status;
use crate::worktrees::scratch::Overlay;
use crate::worktrees::{WorktreeStore, project_key};

/// Directory under an agent's data directory that holds its proof runs.
pub(crate) const PROOFS_DIR: &str = "proofs";
/// Scratch worktree names and their target directories.
pub(crate) const RED_DIR: &str = "red";
pub(crate) const HEAD_DIR: &str = "head";
const RED_TARGET_DIR: &str = "target-red";
const HEAD_TARGET_DIR: &str = "target-head";
/// Parent of the per-command temporary directories of proof runs.
const CONSOLE_DIR: &str = "console";
/// Wall-clock limit of one proof command. Longer than an agent command's,
/// since the first run builds the workspace from nothing.
pub const PROOF_RUN_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// A crate's manifest file name.
const MANIFEST: &str = "Cargo.toml";
/// Paths, under a crate directory, of a library root, a binary root and the
/// directory of extra binaries.
const LIB_ROOT: &str = "src/lib.rs";
const MAIN_ROOT: &str = "src/main.rs";
const BIN_DIR: &str = "src/bin/";
/// The daemon's `PATH` and `HOME` variables.
const PATH_ENV: &str = "PATH";
const HOME_ENV: &str = "HOME";

/// Agents whose proofs are running, so two runs never share a scratch tree.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Takes an agent's place in [`RUNNING`] and gives it back on drop.
pub(crate) struct RunSlot(String);

impl RunSlot {
    pub(crate) fn take(id: &str) -> Option<Self> {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.insert(id.to_owned()).then(|| Self(id.to_owned()))
    }
}

impl Drop for RunSlot {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewProofsParams {
    pub repo_path: PathBuf,
    pub id: String,
    /// `base` and `head` of the `review/prepare` answer.
    pub base: String,
    pub head: String,
}

/// The two scratch worktrees' consoles.
struct ScratchConsole {
    red: ZoneCCargo,
    head: ZoneCCargo,
}

impl ProofConsole for ScratchConsole {
    fn cargo(&self, side: Side, args: &[String]) -> Result<ConsoleRun, String> {
        match side {
            Side::Red => self.red.run(args),
            Side::Head => self.head.run(args),
        }
    }
}

impl Supervisor {
    /// Runs the proofs and gates of the work `review/prepare` answered for,
    /// and answers `{ nodes, errors }`.
    pub(crate) fn handle_review_proofs(&self, params: Value) -> RpcResult {
        let req: ReviewProofsParams = parse_params(params)?;
        let base =
            ObjectId::parse(&req.base).map_err(|e| (INVALID_PARAMS, format!("base: {e}")))?;
        let head =
            ObjectId::parse(&req.head).map_err(|e| (INVALID_PARAMS, format!("head: {e}")))?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        // Also checks that `id` names an agent, so it is safe in a path.
        let agent = store.get(&req.id).map_err(err_code(WORKTREE_ERROR))?;
        let _slot = RunSlot::take(&agent.id).ok_or_else(|| {
            (
                REVIEW_ERROR,
                format!("proofs of `{}` are already running", agent.id),
            )
        })?;
        let mut reader = self.object_reader(&store)?;
        let base_tree = reader.tree_of(base).map_err(err_code(REVIEW_ERROR))?;
        let head_tree = reader.tree_of(head).map_err(err_code(REVIEW_ERROR))?;
        let diff = reader
            .changed_files(base_tree, head_tree)
            .map_err(err_code(REVIEW_ERROR))?;
        let [base_graph, head_graph] = self
            .graphs(&mut reader, [base_tree, head_tree])
            .map_err(|e| (REVIEW_ERROR, e))?;
        let listing = reader
            .list_tree(head_tree)
            .map_err(err_code(REVIEW_ERROR))?;
        let crates = crate_infos(&mut reader, &listing);
        let changed: BTreeSet<String> = diff.changes.iter().map(|c| c.path.clone()).collect();
        let arch = base_graph.arch_diff(&head_graph);
        let plan = plan_proofs(&arch, &crates.keys().cloned().collect(), &changed);
        let in_head: BTreeSet<&str> = listing.files.iter().map(|f| f.path.as_str()).collect();
        let (take, remove): (Vec<String>, Vec<String>) = plan
            .red_files
            .iter()
            .cloned()
            .partition(|p| in_head.contains(p.as_str()));
        let dir = self.agents_dir(&store).join(&agent.id).join(PROOFS_DIR);
        let overlay = Overlay {
            from: head.as_str(),
            take: &take,
            remove: &remove,
        };
        store
            .prepare_scratch(&dir.join(RED_DIR), base.as_str(), Some(&overlay))
            .and_then(|()| store.prepare_scratch(&dir.join(HEAD_DIR), head.as_str(), None))
            .map_err(err_code(WORKTREE_ERROR))?;
        let console = self.scratch_console(&agent.id, &dir, store.common_dir())?;
        let gates = crates.contains_key("");
        let report = run_proofs(&plan, &crates, &console, gates);
        if store.get(&agent.id).is_err() {
            // The worktree was removed while the proofs ran, and its sweep
            // left these copies to this run: remove them now.
            let _ = remove_proofs(&store, &dir);
        }
        Ok(answer(&report, &arch, &head_graph, &changed))
    }

    /// `<data>/agents/<project key>`: the agent directories of `store`'s
    /// project.
    pub(crate) fn agents_dir(&self, store: &WorktreeStore) -> PathBuf {
        self.collective
            .data_dir()
            .join(AGENTS_DIR)
            .join(project_key(store.repo_root()))
    }

    /// Zone C consoles of the red and head scratch worktrees under `dir`.
    fn scratch_console(
        &self,
        id: &str,
        dir: &Path,
        git_common_dir: &Path,
    ) -> Result<ScratchConsole, RpcError> {
        let side = |names| self.zone_cargo(id, dir, names, git_common_dir, PROOF_RUN_TIMEOUT);
        Ok(ScratchConsole {
            red: side((RED_DIR, RED_TARGET_DIR))?,
            head: side((HEAD_DIR, HEAD_TARGET_DIR))?,
        })
    }

    /// A Zone C `cargo` console of the scratch worktree `dir/worktree`,
    /// building into `dir/target`.
    pub(crate) fn zone_cargo(
        &self,
        id: &str,
        dir: &Path,
        (worktree, target): (&str, &str),
        git_common_dir: &Path,
        timeout: Duration,
    ) -> Result<ZoneCCargo, RpcError> {
        let trampoline = self
            .trampoline
            .clone()
            .ok_or_else(|| (REVIEW_ERROR, "no sandbox trampoline".to_owned()))?;
        let path_var = std::env::var_os(PATH_ENV);
        let home = std::env::var_os(HOME_ENV).map(PathBuf::from);
        Ok(ZoneCCargo {
            zone: Arc::new(ZoneCCommand {
                launcher: ZoneLauncher::new(trampoline, path_var.as_deref()),
                leases: Arc::new(self.clone()),
                task_id: id.to_owned(),
                worktree: dir.join(worktree),
                git_common_dir: git_common_dir.to_path_buf(),
                console_dir: dir.join(CONSOLE_DIR),
                canary_env_file: None,
                path_var,
                seq: AtomicU64::new(0),
            }),
            target_dir: dir.join(target),
            home,
            timeout,
        })
    }
}

/// `{ nodes, proofs, summary, errors }`: each test's walkthrough node with
/// its proof merged in, the gates node, each proof as structured data, and
/// the count of each result.
fn answer(
    report: &ProofReport,
    arch: &ArchDiff,
    head: &SymbolGraph,
    changed: &BTreeSet<String>,
) -> Value {
    let mut nodes = Vec::new();
    let mut records = Vec::new();
    let mut summary: BTreeMap<&str, usize> = BTreeMap::new();
    for p in &report.proofs {
        let status = if arch.added_symbols.contains(&p.key) {
            Some(Status::Added.tag())
        } else if arch.changed_symbols.contains(&p.key) {
            Some(Status::Changed.tag())
        } else {
            None
        };
        let lines = head
            .find(&p.key.path, &p.key.qualname)
            .into_iter()
            .find_map(|n| head.symbol(n).filter(|(_, s)| s.kind == p.key.kind))
            .map(|(_, s)| s.lines);
        let test = TestNode {
            key: &p.key,
            lines,
            status,
            in_review: changed.contains(&p.key.path),
        };
        nodes.push(proof_node(&test, p.proof));
        records.push(proof_record(&test, p.proof));
        *summary.entry(p.proof.result_id()).or_default() += 1;
    }
    if !report.gates.is_empty() {
        nodes.push(gate_node(&report.gates));
    }
    json!({
        "nodes": nodes,
        "groups": test_groups(report.proofs.iter().map(|p| p.proof)),
        "proofs": records,
        "summary": summary,
        "errors": report.errors,
    })
}

/// Every crate directory of the head tree (`""` for the root) and what its
/// manifest and file layout say.
pub(crate) fn crate_infos(
    reader: &mut GitReader,
    listing: &TreeListing,
) -> BTreeMap<String, CrateInfo> {
    let paths: BTreeSet<&str> = listing.files.iter().map(|f| f.path.as_str()).collect();
    let mut crates = BTreeMap::new();
    for file in &listing.files {
        let dir = if file.path == MANIFEST {
            ""
        } else if let Some(dir) = file.path.strip_suffix(&format!("/{MANIFEST}")) {
            dir
        } else {
            continue;
        };
        let package = match reader.read_blob(file.blob) {
            Ok(BlobRead::Bytes(bytes)) => std::str::from_utf8(&bytes).ok().and_then(package_name),
            _ => None,
        };
        let under = |rest: &str| {
            if dir.is_empty() {
                rest.to_owned()
            } else {
                format!("{dir}/{rest}")
            }
        };
        let bins = under(BIN_DIR);
        crates.insert(
            dir.to_owned(),
            CrateInfo {
                package,
                has_lib: paths.contains(under(LIB_ROOT).as_str()),
                has_bins: paths.contains(under(MAIN_ROOT).as_str())
                    || paths.iter().any(|p| p.starts_with(&bins)),
            },
        );
    }
    crates
}
