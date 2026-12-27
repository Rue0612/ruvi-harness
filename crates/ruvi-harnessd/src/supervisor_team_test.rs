//! Runs the test that judges a task (decision `0032`): on a scratch copy of
//! the agent's work with the test's code put in, in Zone C, building into a
//! directory the agent never sees. So the agent can't read the test, change
//! it or leave a binary for it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::symbol::SymbolKind;
use collective::plan::{Item, Plan, Task};
use collective::private_fs::create_private_dir;
use collective::team::Failure;
use ruvi_harness_sandbox::{CargoShimDecision, RunStop, classify_cargo};

use crate::agent_zone_c::{CommandConsole, CommandLeases, ConsoleRun};
use crate::agents::AgentSlot;
use crate::git_reader::{ObjectId, ObjectReader, TreeListing};
use crate::proofs::locate;
use crate::proofs::run::test_args;
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcError, Supervisor, WORKTREE_ERROR, err_code,
};
use crate::supervisor_proofs::{PROOF_RUN_TIMEOUT, crate_infos};
use crate::team_judge::{Judged, failure, stops_at_stub};
use crate::worktrees::{AgentWorktree, WorktreeStore};

/// Directory under an agent's own directory for the runs of its test.
const TEST_DIR: &str = "team-test";
/// In it, the scratch worktree, the build and the test's code.
pub(crate) const TREE_DIR: &str = "tree";
const TARGET_DIR: &str = "target";
const CODE_FILE: &str = "code.rs";
/// Added to a worktree's id to name the empty file git copies into it.
const EMPTY_SUFFIX: &str = ".empty";
/// How long to wait before asking again for a place to run the test.
const BUSY_WAIT: Duration = Duration::from_millis(500);

/// Waits for a free command place instead of failing: the agents' own
/// commands may have them all.
#[derive(Debug)]
struct PatientLeases {
    supervisor: Supervisor,
    stop: RunStop,
}

impl CommandLeases for PatientLeases {
    fn acquire(&self, task_id: &str) -> Result<u64, String> {
        loop {
            let taken = self.supervisor.acquire_command_lease(task_id);
            let busy = self.supervisor.quota_snapshot().is_some_and(|quotas| {
                quotas.usage.active_commands >= quotas.limits.max_global_commands
            });
            match taken {
                Err(_) if busy && !self.stop.is_stopped() => thread::sleep(BUSY_WAIT),
                taken => return taken.map_err(|(_, err)| err),
            }
        }
    }

    fn release(&self, lease_id: u64) {
        self.supervisor.release_lease(lease_id);
    }
}

/// What an agent's work is worth.
pub(crate) enum Verdict {
    Passed,
    /// Its test failed.
    Failed(Failure),
    /// Its test passed, but it does not keep a contract of the plan.
    Broken(Failure),
}

/// Where a test runs.
pub(crate) struct TestPlace<'a> {
    /// Whose test it is, for the list of commands.
    pub id: &'a str,
    /// The directory of its scratch copy and its build.
    pub dir: &'a Path,
    /// Ends it.
    pub stop: &'a RunStop,
}

/// A test that ran.
pub(crate) struct Ran {
    pub run: ConsoleRun,
    /// Its path, as libtest prints it.
    pub path: String,
}

impl Ran {
    pub(crate) fn judged<'a>(&'a self, task: &'a Task) -> Judged<'a> {
        Judged {
            path: &self.path,
            file: task.test.file.path(),
            code: &task.test.code,
        }
    }
}

impl Supervisor {
    /// Refuses a plan whose judging tests would replace files of the
    /// project.
    pub(crate) fn check_new_tests(
        &self,
        store: &WorktreeStore,
        plan: &Plan,
    ) -> Result<(), RpcError> {
        let head = store.head().map_err(err_code(WORKTREE_ERROR))?;
        let mut reader = self.shared_store_reader(store);
        let listing = files_of(&mut reader, &head).map_err(|err| (REVIEW_ERROR, err))?;
        // One that is saved and not committed is the user's too.
        let taken = |item: &Item| {
            listing.files.iter().any(|file| file.path == item.path())
                || store
                    .repo_root()
                    .join(item.path())
                    .symlink_metadata()
                    .is_ok()
        };
        match plan.tasks.iter().find(|task| taken(&task.test.file)) {
            None => Ok(()),
            Some(task) => Err((
                INVALID_PARAMS,
                format!(
                    "the test of task `{}` must be a new file, and the project has `{}`",
                    task.id, task.test.file
                ),
            )),
        }
    }

    /// Puts an empty file where the test of a task will be, so the agent can
    /// declare it as a module and still build.
    pub(crate) fn leave_empty_test(
        &self,
        store: &WorktreeStore,
        worktree: &AgentWorktree,
        test: &Item,
    ) -> Result<(), RpcError> {
        let dir = self.agents_dir(store);
        create_private_dir(&dir).map_err(err_code(WORKTREE_ERROR))?;
        let staging = dir.join(format!("{}{EMPTY_SUFFIX}", worktree.id));
        let left = store.write_scratch(&worktree.path, test.path(), "", &staging);
        let _ = std::fs::remove_file(&staging);
        left.map_err(err_code(WORKTREE_ERROR))
    }

    /// What the work of the agent in `slot` on `task` is worth: its test, and
    /// then the contracts of the plan.
    ///
    /// # Errors
    /// When the test could not run, which says nothing about the agent.
    pub(crate) fn run_task_test(
        &self,
        goal: &str,
        task: &str,
        slot: &AgentSlot,
    ) -> Result<Verdict, String> {
        let known = self.goals.look(goal, |goal| {
            let with = goal.team.work(task).and_then(|work| work.code());
            let joins = with.is_some_and(|code| !code.with.is_empty());
            let plan = goal.team.plan();
            Some((plan.clone(), plan.task(task)?.clone(), joins))
        });
        let (plan, task, joins) = known.flatten().ok_or("the goal is gone")?;
        let store = open(self, &slot.info.repo_root)?;
        let id = &slot.info.id;
        let text = |err: crate::worktrees::WorktreeError| err.to_string();
        store
            .checkpoint(id, &self.config.checkpoint_message, &self.config.identity())
            .map_err(text)?;
        let tip = store.review_range(id).map_err(text)?.tip;
        self.goals.change(goal, |goal| {
            // Refused when the user stopped it meanwhile.
            let _ = goal.team.is_at(&task.id, id, &tip);
        });
        let place = TestPlace {
            id,
            dir: &self.test_dir(&store, id),
            stop: &slot.commands,
        };
        let Some(ran) = self.run_test_at(&store, &tip, &task, &place)? else {
            return Ok(Verdict::Failed(no_crate(&task)));
        };
        if slot.is_stopped() {
            return Err("the agent was stopped".to_owned());
        }
        let used = plan.contracts_called(&task.needs);
        let used: Vec<&str> = used.iter().map(|contract| contract.item.path()).collect();
        // It got to what another agent still writes: only the test on the
        // work of both can tell.
        let waits = joins && stops_at_stub(&ran.run, &ran.path, &used);
        if let Some(failure) = failure(&ran.run, &ran.judged(&task))
            && !waits
        {
            return Ok(Verdict::Failed(failure));
        }
        let broken = self.broken_contracts(&store, &tip, &plan, &task)?;
        Ok(broken.map_or(Verdict::Passed, Verdict::Broken))
    }

    /// Runs the test of `task` on a scratch copy of `commit`. `None` when it
    /// is in no crate that cargo can test.
    ///
    /// # Errors
    /// When it could not run.
    pub(crate) fn run_test_at(
        &self,
        store: &WorktreeStore,
        commit: &str,
        task: &Task,
        place: &TestPlace<'_>,
    ) -> Result<Option<Ran>, String> {
        let text = |err: crate::worktrees::WorktreeError| err.to_string();
        let mut reader = self.shared_store_reader(store);
        let listing = files_of(&mut reader, commit)?;
        let crates = crate_infos(&mut reader, &listing);
        let key = SymbolKey {
            path: task.test.file.path().to_owned(),
            qualname: task.test.name.clone(),
            kind: SymbolKind::Fn,
        };
        let planned = locate(&key, &crates.keys().cloned().collect());
        let args = planned.as_ref().and_then(|test| {
            let info = crates.get(&test.crate_dir)?;
            test_args(info, &test.target, &[test])
        });
        let (Some(planned), Some(args)) = (planned, args) else {
            return Ok(None);
        };
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let args = match classify_cargo(&words) {
            CargoShimDecision::Run { args, .. } => args,
            CargoShimDecision::Deny { message } => return Err(message.to_owned()),
        };
        let tree = place.dir.join(TREE_DIR);
        store.prepare_scratch(&tree, commit, None).map_err(text)?;
        let (path, code) = (task.test.file.path(), task.test.code.as_str());
        store
            .write_scratch(&tree, path, code, &place.dir.join(CODE_FILE))
            .map_err(text)?;
        let dirs = (TREE_DIR, TARGET_DIR);
        let mut console = self
            .zone_cargo(place.id, place.dir, dirs, PROOF_RUN_TIMEOUT)
            .map_err(|(_, err)| err)?;
        // Nobody else has it yet, so this always changes it.
        if let Some(zone) = Arc::get_mut(&mut console.zone) {
            zone.stop = place.stop.clone();
            zone.leases = Arc::new(PatientLeases {
                supervisor: self.clone(),
                stop: place.stop.clone(),
            });
        }
        Ok(Some(Ran {
            run: console.run(&args)?,
            path: planned.test_path,
        }))
    }

    /// Removes the scratch copy of `agent`, before its directory goes.
    pub(crate) fn remove_test_tree(&self, root: &Path, agent: &str) {
        let Ok(store) = open(self, root) else {
            return;
        };
        let tree = self.test_dir(&store, agent).join(TREE_DIR);
        if let Err(err) = store.remove_scratch(&tree) {
            eprintln!("ruvi-harnessd: the test copy of `{agent}` is not removed: {err}");
        }
    }

    fn test_dir(&self, store: &WorktreeStore, agent: &str) -> PathBuf {
        self.agents_dir(store).join(agent).join(TEST_DIR)
    }
}

pub(crate) fn open(supervisor: &Supervisor, root: &Path) -> Result<WorktreeStore, String> {
    WorktreeStore::open(root, supervisor.collective.data_dir()).map_err(|err| err.to_string())
}

pub(crate) fn files_of(
    reader: &mut impl ObjectReader,
    commit: &str,
) -> Result<TreeListing, String> {
    let commit = ObjectId::parse(commit).map_err(|err| err.to_string())?;
    let tree = reader.tree_of(commit).map_err(|err| err.to_string())?;
    reader.list_tree(tree).map_err(|err| err.to_string())
}

pub(crate) fn no_crate(task: &Task) -> Failure {
    Failure {
        message: format!("`{}` is in no crate that cargo can test", task.test.file),
        at: None,
    }
}
