//! `review/proofs`: Red→Green test proofs and the three gates for an agent's
//! reviewed work (`docs/test-proofs-design.md`), as review map nodes the
//! plugin adds to the walkthrough with `ui/flow/update`.
//!
//! Tests run on a throwaway copy of the user's files (decision 0029), never
//! the agent's, in two scratch worktrees under the daemon's data directory:
//! `head` has the agent's work joined in, and `red` has only its test files.
//! **Safest:** each has its own `CARGO_TARGET_DIR` the agent never mounts, so
//! an agent cannot plant a test binary that cargo would reuse.

use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use collective::cartography::arch_diff::ArchDiff;
use collective::cartography::graph::SymbolGraph;
use ruvi_harness_sandbox::{RunStop, Sandboxes};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_zone_c::{Caller, CommandConsole, ConsoleRun, ZoneCCommand};
use crate::agents::AGENTS_DIR;
use crate::git_reader::{BlobRead, GitReader, ObjectId, ObjectReader, TreeListing};
use crate::proofs::run::{CrateInfo, ProofConsole, ProofReport, Side, package_name, run_proofs};
use crate::proofs::{
    TestNode, gate_node, plan_proofs, proof_node, proof_record, test_groups, untested_node,
};
use crate::review::MAX_REVIEW_FILES;
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::supervisor_joined::{Held, Work};
use crate::supervisor_proof_runs::{ProvenKey, RunSlot, Trees};
use crate::supervisor_proofs_cleanup::remove_proofs;
use crate::walkthrough::Status;
use crate::worktrees::closed::delete;
use crate::worktrees::photo::{OpenText, Photo};
use crate::worktrees::scratch::{Overlay, scratch_git};
use crate::worktrees::{WorktreeStore, project_key};

/// Directory under an agent's data directory that holds its proof runs.
pub(crate) const PROOFS_DIR: &str = "proofs";
/// Scratch worktree names and their target directories.
pub(crate) const RED_DIR: &str = "red";
pub(crate) const HEAD_DIR: &str = "head";
const SCRATCH_DIRS: &[&str] = &[RED_DIR, HEAD_DIR];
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

/// Build directories of one run, which go when it ends: gigabytes that only
/// another review would use.
pub(crate) struct Builds(pub(crate) Vec<PathBuf>);

impl Drop for Builds {
    fn drop(&mut self) {
        for dir in &self.0 {
            if let Err(err) = delete(dir) {
                let dir = dir.display();
                eprintln!("ruvi-harnessd: the build in {dir} is not removed: {err}");
            }
        }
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
    /// Files whose text in the editor counts instead of the one on disk: they
    /// hold accepted code that the user has not saved.
    #[serde(default)]
    pub open: Vec<OpenText>,
    /// The caller's id for this run, for `review/proofs_stop`. No two runs
    /// have the same.
    #[serde(default)]
    pub run: Option<String>,
}

impl ReviewProofsParams {
    /// `base` and `head`, checked.
    pub(crate) fn commits(&self) -> Result<[ObjectId; 2], RpcError> {
        let parse = |name: &str, id: &str| {
            ObjectId::parse(id).map_err(|e| (INVALID_PARAMS, format!("{name}: {e}")))
        };
        if self.open.len() > MAX_REVIEW_FILES {
            return Err((INVALID_PARAMS, "too many open files".to_owned()));
        }
        Ok([parse("base", &self.base)?, parse("head", &self.head)?])
    }
}

/// The user's files with the agent's work joined in, ready to compare.
pub(crate) struct JoinedTrees {
    reader: GitReader,
    /// The commits of the copy without the review's change and with it.
    commits: [ObjectId; 2],
    pub trees: Trees,
}

/// Whether a scratch worktree is ready, or why not.
type Prepared = Result<(), String>;

/// The two scratch worktrees' consoles.
struct ScratchConsole<'a> {
    red: ZoneCCargo,
    head: ZoneCCargo,
    /// Takes the test files out of `red`, once: what is left is the code
    /// without the agent's change.
    before: LazyCell<Prepared, Box<dyn FnOnce() -> Prepared + 'a>>,
}

impl ProofConsole for ScratchConsole<'_> {
    fn cargo(&self, side: Side, args: &[String]) -> Result<ConsoleRun, String> {
        match side {
            Side::Red => self.red.run(args),
            Side::Head => self.head.run(args),
            Side::Before => {
                LazyCell::force(&self.before).clone()?;
                self.red.run(args)
            }
        }
    }
}

impl Supervisor {
    /// Runs the proofs and gates of the work `review/prepare` answered for,
    /// and answers `{ nodes, errors }`.
    pub(crate) fn handle_review_proofs(&self, params: Value) -> RpcResult {
        let req: ReviewProofsParams = parse_params(params)?;
        let [base, head] = req.commits()?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        // Also checks that `id` names an agent, so it is safe in a path.
        let agent = store.get(&req.id).map_err(err_code(WORKTREE_ERROR))?;
        let dir = self.agents_dir(&store).join(&agent.id).join(PROOFS_DIR);
        let slot = RunSlot::take_for(&dir, req.run.as_deref()).ok_or_else(|| {
            (
                REVIEW_ERROR,
                format!("proofs of `{}` are already running", agent.id),
            )
        })?;
        let range = store
            .review_range(&agent.id)
            .map_err(err_code(WORKTREE_ERROR))?;
        let done = self.done_before(&store, &agent.id, &range, base.as_str())?;
        let sent = self.sent_files(&store, &agent.id);
        let _builds = Builds(
            [RED_TARGET_DIR, HEAD_TARGET_DIR]
                .map(|name| dir.join(name))
                .to_vec(),
        );
        let answer = {
            let photo = Photo::new(&store, &dir, SCRATCH_DIRS, head.as_str())
                .map_err(err_code(WORKTREE_ERROR))?;
            let work = Work {
                start: &range.fork,
                done: &done,
                base: base.as_str(),
                head: head.as_str(),
                sent: &sent,
            };
            self.prove(&agent.id, &photo, &req.open, &work, &slot)
        };
        if store.get(&agent.id).is_err() {
            // The worktree was removed while the proofs ran, and its sweep
            // left these copies to this run: remove them now.
            let _ = remove_proofs(&store, &dir);
        }
        answer
    }

    /// The user's files in `photo` without `work` and with it, or the files
    /// that can't be joined.
    pub(crate) fn joined_trees(
        &self,
        photo: &Photo<'_>,
        open: &[OpenText],
        work: &Work<'_>,
    ) -> Result<Result<JoinedTrees, Vec<Held>>, RpcError> {
        let mut joiner = self.joiner(self.photo_reader(photo)?)?;
        let sides = match self.join_with_files(photo, &mut joiner, open, work)? {
            Ok(sides) => sides,
            Err(held) => return Ok(Err(held)),
        };
        let commit = |id: &str| ObjectId::parse(id).map_err(err_code(REVIEW_ERROR));
        let commits = [commit(&sides.before)?, commit(&sides.after)?];
        let mut reader = joiner.reader;
        let mut tree = |commit| reader.tree_of(commit).map_err(err_code(REVIEW_ERROR));
        let trees = [tree(commits[0])?, tree(commits[1])?];
        Ok(Ok(JoinedTrees {
            reader,
            commits,
            trees,
        }))
    }

    /// Runs the proofs and gates of `work` on the user's files in `photo`,
    /// or answers what they showed when everything passed on the same files.
    fn prove(
        &self,
        id: &str,
        photo: &Photo<'_>,
        open: &[OpenText],
        work: &Work<'_>,
        slot: &RunSlot,
    ) -> RpcResult {
        let joined = match self.joined_trees(photo, open, work)? {
            Ok(joined) => joined,
            Err(held) => return Ok(untested(&held)),
        };
        slot.tests(joined.trees);
        let commit = |id: &str| ObjectId::parse(id).map_err(err_code(REVIEW_ERROR));
        let key = ProvenKey {
            dir: photo.dir().to_owned(),
            review: [commit(work.base)?, commit(work.head)?],
            trees: joined.trees,
        };
        if let Some(answer) = self.proven.get(&key) {
            return Ok(answer);
        }
        slot.check()?;
        let mut reader = joined.reader;
        let ([base, head], [base_tree, head_tree]) = (joined.commits, joined.trees);
        let diff = reader
            .changed_files(base_tree, head_tree)
            .map_err(err_code(REVIEW_ERROR))?;
        let objects = photo.objects();
        let [base_graph, head_graph] = self
            .graphs(&objects[0], &mut reader, [base_tree, head_tree])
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
        let overlay = Overlay {
            from: head.as_str(),
            take: &take,
            remove: &remove,
        };
        let (store, dir) = (photo.store(), photo.dir());
        store
            .prepare_scratch(&dir.join(RED_DIR), base.as_str(), Some(&overlay))
            .and_then(|()| store.prepare_scratch(&dir.join(HEAD_DIR), head.as_str(), None))
            .map_err(err_code(WORKTREE_ERROR))?;
        let console = self.scratch_console(id, photo, base.as_str(), slot.stop())?;
        let gates = crates.contains_key("");
        let report = run_proofs(&plan, &crates, &console, gates);
        slot.check()?;
        let answer = answer(&report, &arch, &head_graph, &changed);
        self.proven.keep(key, &report, &answer);
        Ok(answer)
    }

    /// `<data>/agents/<project key>`: the agent directories of `store`'s
    /// project.
    pub(crate) fn agents_dir(&self, store: &WorktreeStore) -> PathBuf {
        self.collective
            .data_dir()
            .join(AGENTS_DIR)
            .join(project_key(store.repo_root()))
    }

    /// Zone C consoles of the red and head scratch worktrees of `photo`.
    /// `before` is the commit without the agent's change.
    fn scratch_console<'a>(
        &self,
        id: &str,
        photo: &'a Photo<'_>,
        before: &'a str,
        stop: &RunStop,
    ) -> Result<ScratchConsole<'a>, RpcError> {
        let side = |names| self.zone_cargo(id, photo.dir(), names, (PROOF_RUN_TIMEOUT, stop));
        Ok(ScratchConsole {
            red: side((RED_DIR, RED_TARGET_DIR))?,
            head: side((HEAD_DIR, HEAD_TARGET_DIR))?,
            before: LazyCell::new(Box::new(move || {
                let red = photo.dir().join(RED_DIR);
                let prepared = photo.store().prepare_scratch(&red, before, None);
                prepared.map_err(|err| err.to_string())
            })),
        })
    }

    /// A Zone C `cargo` console of the scratch worktree `dir/worktree`,
    /// building into `dir/target`, until `timeout` or `stop`.
    pub(crate) fn zone_cargo(
        &self,
        id: &str,
        dir: &Path,
        (worktree, target): (&str, &str),
        (timeout, stop): (Duration, &RunStop),
    ) -> Result<ZoneCCargo, RpcError> {
        let own_program = self.own_program.clone().ok_or_else(|| {
            (
                REVIEW_ERROR,
                "the harness cannot find its own program".to_owned(),
            )
        })?;
        let path_var = std::env::var_os(PATH_ENV);
        let home = std::env::var_os(HOME_ENV).map(PathBuf::from);
        Ok(ZoneCCargo {
            zone: Arc::new(ZoneCCommand {
                sandboxes: Sandboxes::new(own_program),
                leases: Arc::new(self.clone()),
                task_id: id.to_owned(),
                worktree: dir.join(worktree),
                git: scratch_git(&dir.join(worktree)),
                console_dir: dir.join(CONSOLE_DIR),
                canary_env_file: None,
                path_var,
                seq: AtomicU64::new(0),
                stop: stop.clone(),
                caller: Caller::Review,
            }),
            target_dir: dir.join(target),
            home,
            timeout,
            incremental: false,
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

/// The answer when `held` files could not be joined with the user's.
fn untested(held: &[Held]) -> Value {
    json!({
        "nodes": [untested_node(held)],
        "groups": [],
        "proofs": [],
        "summary": {},
        "errors": [],
    })
}

/// Every crate directory of the head tree (`""` for the root) and what its
/// manifest and file layout say.
pub(crate) fn crate_infos(
    reader: &mut impl ObjectReader,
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
