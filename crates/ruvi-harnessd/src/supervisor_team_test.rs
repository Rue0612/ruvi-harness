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

use crate::agent_zone_c::{CommandConsole, CommandLeases};
use crate::agents::AgentSlot;
use crate::git_reader::{GitReader, ObjectId, TreeListing};
use crate::proofs::locate;
use crate::proofs::run::test_args;
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcError, Supervisor, WORKTREE_ERROR, err_code,
};
use crate::supervisor_proofs::{PROOF_RUN_TIMEOUT, crate_infos};
use crate::team_judge::{Judged, failure};
use crate::worktrees::{AgentWorktree, WorktreeStore};

/// Directory under an agent's own directory for the runs of its test.
const TEST_DIR: &str = "team-test";
/// In it, the scratch worktree, the build and the test's code.
const TREE_DIR: &str = "tree";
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

impl Supervisor {
    /// Refuses a plan whose judging tests would replace files of the
    /// project.
    pub(crate) fn check_new_tests(
        &self,
        store: &WorktreeStore,
        plan: &Plan,
    ) -> Result<(), RpcError> {
        let head = store.head().map_err(err_code(WORKTREE_ERROR))?;
        let mut reader = self.object_reader(store)?;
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

    /// How the test of `task` fails on the work of the agent in `slot`, or
    /// `None` when it passes.
    ///
    /// # Errors
    /// When the test could not run, which says nothing about the agent.
    pub(crate) fn run_task_test(
        &self,
        goal: &str,
        task: &str,
        slot: &AgentSlot,
    ) -> Result<Option<Failure>, String> {
        let task = self
            .goals
            .look(goal, |goal| {
                let mut tasks = goal.team.plan().tasks.iter();
                tasks.find(|t| t.id == task).cloned()
            })
            .flatten()
            .ok_or("the goal is gone")?;
        let store = open(self, &slot.info.repo_root)?;
        let id = &slot.info.id;
        let text = |err: crate::worktrees::WorktreeError| err.to_string();
        store
            .checkpoint(id, &self.config.checkpoint_message, &self.config.identity())
            .map_err(text)?;
        let head = store.review_range(id).map_err(text)?.tip;
        let mut reader = self.object_reader(&store).map_err(|(_, err)| err)?;
        let listing = files_of(&mut reader, &head)?;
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
            return Ok(Some(no_crate(&task)));
        };
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let args = match classify_cargo(&words) {
            CargoShimDecision::Run { args, .. } => args,
            CargoShimDecision::Deny { message } => return Err(message.to_owned()),
        };
        let dir = self.test_dir(&store, id);
        let tree = dir.join(TREE_DIR);
        store.prepare_scratch(&tree, &head, None).map_err(text)?;
        let (path, code) = (task.test.file.path(), task.test.code.as_str());
        store
            .write_scratch(&tree, path, code, &dir.join(CODE_FILE))
            .map_err(text)?;
        let mut console = self
            .zone_cargo(id, &dir, (TREE_DIR, TARGET_DIR), PROOF_RUN_TIMEOUT)
            .map_err(|(_, err)| err)?;
        // Nobody else has it yet, so this always changes it.
        if let Some(zone) = Arc::get_mut(&mut console.zone) {
            zone.stop = slot.commands.clone();
            zone.leases = Arc::new(PatientLeases {
                supervisor: self.clone(),
                stop: slot.commands.clone(),
            });
        }
        let run = console.run(&args)?;
        if slot.is_stopped() {
            return Err("the agent was stopped".to_owned());
        }
        let judged = Judged {
            path: &planned.test_path,
            file: path,
            code,
        };
        Ok(failure(&run, &judged))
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

fn open(supervisor: &Supervisor, root: &Path) -> Result<WorktreeStore, String> {
    WorktreeStore::open(root, supervisor.collective.data_dir()).map_err(|err| err.to_string())
}

fn files_of(reader: &mut GitReader, commit: &str) -> Result<TreeListing, String> {
    let commit = ObjectId::parse(commit).map_err(|err| err.to_string())?;
    let tree = reader.tree_of(commit).map_err(|err| err.to_string())?;
    reader.list_tree(tree).map_err(|err| err.to_string())
}

fn no_crate(task: &Task) -> Failure {
    Failure {
        message: format!("`{}` is in no crate that cargo can test", task.test.file),
        at: None,
    }
}
