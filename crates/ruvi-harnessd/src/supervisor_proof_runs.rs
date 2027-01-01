//! The runs that test open reviews: which are going, `review/proofs_stop`,
//! and what the last ones showed (`docs/test-proofs-design.md` §7).

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harness_sandbox::RunStop;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::git_reader::ObjectId;
use crate::proofs::run::ProofReport;
use crate::proofs::{GateResult, Proof, Unprovable};
use crate::supervisor::{
    CANCELLED, REVIEW_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::supervisor_joined::Work;
use crate::supervisor_mutants::MUTANT_DIR;
use crate::supervisor_proofs::{PROOFS_DIR, ReviewProofsParams};
use crate::supervisor_prove::FINDING_DIR;
use crate::worktrees::WorktreeStore;
use crate::worktrees::photo::Photo;

/// Where the files are joined to see whether a run still tests them, under
/// the agent's proofs directory. The run itself has its own copy.
pub(crate) const LOOK_DIR: &str = "look";
/// How many stops that came before their run are kept.
const MAX_EARLY_STOPS: usize = 32;
/// How many results are kept, of all agents.
const MAX_PROVEN: usize = 32;

/// The files without the review's change, and with it.
pub(crate) type Trees = [ObjectId; 2];

static RUNS: Mutex<Runs> = Mutex::new(Runs {
    going: BTreeMap::new(),
    early: VecDeque::new(),
});

struct Runs {
    /// By the directory where proofs or mutants run, so two runs never share
    /// a scratch tree. Agents of two projects can have the same id, not the
    /// same directory.
    going: BTreeMap<PathBuf, Going>,
    /// Runs that were stopped before they were here, the oldest first.
    early: VecDeque<String>,
}

struct Going {
    /// The caller's id for it, which names it to stop it.
    run: Option<String>,
    stop: RunStop,
    /// What it tests, once that is known.
    trees: Option<Trees>,
}

fn runs() -> MutexGuard<'static, Runs> {
    RUNS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A directory's place among the runs, given back on drop.
pub(crate) struct RunSlot {
    dir: PathBuf,
    stop: RunStop,
}

impl RunSlot {
    /// The place of `dir`, unless it is taken.
    pub(crate) fn take(dir: &Path) -> Option<Self> {
        Self::take_for(dir, None)
    }

    /// The same for the run that the caller calls `run`.
    pub(crate) fn take_for(dir: &Path, run: Option<&str>) -> Option<Self> {
        let mut runs = runs();
        if runs.going.contains_key(dir) {
            return None;
        }
        let stop = RunStop::default();
        if let Some(at) = runs.early.iter().position(|early| Some(&**early) == run) {
            runs.early.remove(at);
            stop.stop();
        }
        let going = Going {
            run: run.map(str::to_owned),
            stop: stop.clone(),
            trees: None,
        };
        runs.going.insert(dir.to_owned(), going);
        Some(Self {
            dir: dir.to_owned(),
            stop,
        })
    }

    /// What ends its commands.
    pub(crate) const fn stop(&self) -> &RunStop {
        &self.stop
    }

    /// Notes that it tests `trees`.
    pub(crate) fn tests(&self, trees: Trees) {
        if let Some(going) = runs().going.get_mut(&self.dir) {
            going.trees = Some(trees);
        }
    }

    /// Fails once the run was stopped: what it has then is no result.
    pub(crate) fn check(&self) -> Result<(), RpcError> {
        if self.stop.is_stopped() {
            return Err((CANCELLED, "the tests of this review were stopped".into()));
        }
        Ok(())
    }
}

impl Drop for RunSlot {
    fn drop(&mut self) {
        runs().going.remove(&self.dir);
    }
}

/// Stops `run`, now or when it comes.
fn stop(run: &str) -> bool {
    let mut runs = runs();
    let mut going = runs.going.values();
    if let Some(going) = going.find(|going| going.run.as_deref() == Some(run)) {
        going.stop.stop();
        return true;
    }
    if runs.early.len() == MAX_EARLY_STOPS {
        runs.early.pop_front();
    }
    runs.early.push_back(run.to_owned());
    false
}

/// Stops `run` in `dir` unless it tests `trees`; `None` is work that can't be
/// joined with the files any more.
fn stop_unless(dir: &Path, run: &str, trees: Option<Trees>) -> bool {
    let runs = runs();
    let going = runs.going.get(dir);
    let Some(going) = going.filter(|going| going.run.as_deref() == Some(run)) else {
        return false;
    };
    // What it tests is not known while it copies the files. The copy may be
    // from before they changed.
    let outdated = going.trees.is_none() || going.trees != trees;
    if outdated {
        going.stop.stop();
    }
    outdated
}

/// Which review a result is of, and which files it was tested on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProvenKey {
    /// The agent's proofs directory.
    pub dir: PathBuf,
    /// The review's `base` and `head`.
    pub review: [ObjectId; 2],
    pub trees: Trees,
}

/// What reviews showed when everything passed. Only in memory, and only from
/// the daemon's own runs: an agent has no way to put anything here.
#[derive(Clone, Debug, Default)]
pub(crate) struct Proven(Arc<Mutex<VecDeque<(ProvenKey, Value)>>>);

impl Proven {
    fn lock(&self) -> MutexGuard<'_, VecDeque<(ProvenKey, Value)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `key` showed.
    pub(crate) fn get(&self, key: &ProvenKey) -> Option<Value> {
        let kept = self.lock();
        let found = kept.iter().find(|(of, _)| of == key);
        found.map(|(_, answer)| answer.clone())
    }

    /// Keeps `answer`, made of `report`, when nothing failed or was cut
    /// short. Anything else is tested again.
    pub(crate) fn keep(&self, key: ProvenKey, report: &ProofReport, answer: &Value) {
        if !is_clean(report) {
            return;
        }
        let mut kept = self.lock();
        if kept.len() == MAX_PROVEN {
            kept.pop_front();
        }
        kept.push_back((key, answer.clone()));
    }
}

fn is_clean(report: &ProofReport) -> bool {
    // Once the user downloads a missing crate, the same files can be tested.
    let failed = |proof| {
        let missing_crate = Proof::NotProvable(Unprovable::MissingCrate);
        matches!(proof, Proof::Failing | Proof::Unfinished) || proof == missing_crate
    };
    report.errors.is_empty()
        && report.gates.iter().all(|(_, r)| *r == GateResult::Passed)
        && !report.proofs.iter().any(|test| failed(test.proof))
}

#[derive(Deserialize)]
struct StopParams {
    /// The `run` of the `review/proofs`, `review/mutants` or `review/prove`
    /// to stop.
    run: String,
    /// The review and the files as they are now: it is stopped only if it
    /// tests something else.
    #[serde(default)]
    unless: Option<ReviewProofsParams>,
}

impl Supervisor {
    /// The place of `dir` for `run`, unless it is taken. The run is stopped
    /// already when the last Ruvi closed after asking for it.
    pub(crate) fn take_run(&self, dir: &Path, run: Option<&str>) -> Option<RunSlot> {
        let slot = RunSlot::take_for(dir, run)?;
        if self.life.left_alone() {
            slot.stop.stop();
        }
        Some(slot)
    }

    /// Stops every run of this daemon's project.
    pub(crate) fn stop_all_runs(&self) {
        let data = self.collective.data_dir();
        let runs = runs();
        for (_, going) in runs.going.iter().filter(|(dir, _)| dir.starts_with(data)) {
            going.stop.stop();
        }
    }

    /// Stops the run of a review that nobody waits for any more, and answers
    /// `{ stopped }`. The run's own call fails with `CANCELLED`.
    pub(crate) fn handle_proofs_stop(&self, params: Value) -> RpcResult {
        let req: StopParams = parse_params(params)?;
        let stopped = match &req.unless {
            None => stop(&req.run),
            Some(review) => self.stop_if_outdated(&req.run, review)?,
        };
        Ok(json!({ "stopped": stopped }))
    }

    /// Stops `run` unless it tests what `review` is now.
    fn stop_if_outdated(&self, run: &str, review: &ReviewProofsParams) -> Result<bool, RpcError> {
        let [base, head] = review.commits()?;
        let store = WorktreeStore::open(&review.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let agent = store.get(&review.id).map_err(err_code(WORKTREE_ERROR))?;
        let dir = self.agents_dir(&store).join(&agent.id).join(PROOFS_DIR);
        let look = dir.join(LOOK_DIR);
        let _slot = RunSlot::take(&look)
            .ok_or_else(|| (REVIEW_ERROR, "its files are already compared".to_owned()))?;
        let range = store
            .review_range(&agent.id)
            .map_err(err_code(WORKTREE_ERROR))?;
        let done = self.done_before(&store, &agent.id, &range, base.as_str())?;
        let sent = self.sent_files(&store, &agent.id);
        let photo =
            Photo::new(&store, &look, &[], head.as_str()).map_err(err_code(WORKTREE_ERROR))?;
        let work = Work {
            start: &range.fork,
            done: &done,
            base: base.as_str(),
            head: head.as_str(),
            sent: &sent,
        };
        let joined = self.joined_trees(&photo, &review.open, &work)?;
        Ok(stop_unless(&dir, run, joined.ok().map(|j| j.trees)))
    }
}

/// The places of everything that runs under the proofs directory `dir`, or
/// `None` while any of it is taken.
pub(crate) fn take_all(dir: &Path) -> Option<[RunSlot; 4]> {
    Some([
        RunSlot::take(dir)?,
        RunSlot::take(&dir.join(MUTANT_DIR))?,
        RunSlot::take(&dir.join(FINDING_DIR))?,
        RunSlot::take(&dir.join(LOOK_DIR))?,
    ])
}

#[cfg(test)]
#[path = "supervisor_proof_runs_tests.rs"]
mod tests;
