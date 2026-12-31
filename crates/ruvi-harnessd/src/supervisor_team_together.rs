//! Tests tasks that share a contract as one (decision `0036`): the works of
//! the agents are joined on the commit of the user they started from, on a
//! scratch copy of the harness, and the judging test of the one that uses
//! the contract runs there. No agent sees that copy, and what each hears
//! about a failure has no word of the other's code or of the output.

use std::path::{Path, PathBuf};
use std::thread;

use collective::plan::{Plan, Task};
use collective::team::{Code, Failure, Together};
use ruvi_harness_sandbox::RunStop;

use crate::lifetime::Kind;
use crate::supervisor::Supervisor;
use crate::supervisor_joined::{Held, join_into};
use crate::supervisor_team_run::LONGEST_WAIT;
use crate::supervisor_team_test::{TREE_DIR, TestPlace, files_of, no_crate, open};
use crate::team_judge::failure_together;
use crate::worktrees::closed::delete;
use crate::worktrees::tree_draft::TreeDraft;
use crate::worktrees::{WorktreeStore, project_key};

/// Directory under the daemon's data directory for these tests: one for
/// each project, goal and task in it. A build is only used again for the
/// same task, so the code of one can't leave a file for another's test.
const TESTS_DIR: &str = "team-tests";
/// The index the works are joined in.
const INDEX_FILE: &str = "index";
/// Message of the commits here. No one sees them.
const MESSAGE: &str = "together";
/// What both sides hear when their works don't join.
const DO_NOT_JOIN: &str = "it can't run, because both changed the same code";

impl Supervisor {
    /// Tests the tasks of `goal` together, each time some are ready, until
    /// it is over.
    pub(crate) fn test_goal_together(&self, goal: &str) {
        let known = self.goals.look(goal, |goal| {
            let shares = !goal.team.plan().contracts.is_empty();
            let ids = goal.team.plan().tasks.iter().map(|task| task.id.clone());
            shares.then(|| (goal.repo_root.clone(), ids.collect(), goal.tests()))
        });
        let Some((root, tasks, stop)) = known.flatten() else {
            return;
        };
        let (supervisor, goal) = (self.clone(), goal.to_owned());
        thread::spawn(move || {
            let tests = GoalTests {
                dir: supervisor.goal_tests_dir(&root, &goal),
                root,
                tasks,
                stop,
            };
            loop {
                let seen = supervisor.agents.changes().count();
                let next = supervisor.goals.look(&goal, |goal| {
                    // The user may change a stuck task, and agents a contract.
                    let with_plan = |test| (test, goal.team.plan().clone());
                    (!goal.is_over()).then(|| goal.team.to_test_together().map(with_plan))
                });
                match next.flatten() {
                    Some(together) => {
                        // Entered only with a test to run: each entry keeps
                        // the daemon a while longer.
                        let runs = together
                            .and_then(|test| Some((test, supervisor.life.enter(Kind::Turn)?)));
                        if let Some(((together, plan), _busy)) = runs {
                            supervisor.test_and_tell(&goal, &tests, &plan, &together);
                        } else {
                            supervisor.agents.changes().wait(seen, LONGEST_WAIT);
                        }
                    }
                    None => break,
                }
            }
            if let Err(err) = supervisor.remove_goal_tests(&tests) {
                eprintln!("ruvi-harnessd: the test copies of `{goal}` are not removed: {err}");
            }
        });
    }

    fn goal_tests_dir(&self, root: &Path, goal: &str) -> PathBuf {
        let data = self.collective.data_dir();
        data.join(TESTS_DIR).join(project_key(root)).join(goal)
    }

    fn test_and_tell(&self, goal: &str, tests: &GoalTests, plan: &Plan, together: &Together) {
        let failure = self.test_together(tests, plan, together);
        self.goals.change(goal, |goal| match failure {
            // It ended because the goal did.
            _ if goal.is_over() => {}
            Ok(None) => goal.team.passed_together(together),
            Ok(Some(failure)) => goal.team.failed_together(together, failure),
            Err(why) => goal.team.pause(&why),
        });
    }

    /// How the test fails on all the works, or `None` when it passes.
    ///
    /// # Errors
    /// When it could not run, which says nothing about the agents.
    fn test_together(
        &self,
        tests: &GoalTests,
        plan: &Plan,
        together: &Together,
    ) -> Result<Option<Failure>, String> {
        let task = plan.task(&together.task).ok_or("no such task")?;
        let store = open(self, &tests.root)?;
        let started = together.works.last().ok_or("no work to test")?;
        let mut reader = self.object_reader(&store).map_err(|(_, err)| err)?;
        let listing = files_of(&mut reader, &started.head)?;
        let known = || {
            let planned = plan.tasks.iter().flat_map(planned_paths);
            planned.chain(listing.files.iter().map(|file| file.path.as_str()))
        };
        let dir = tests.dir.join(&task.id);
        let commit = match self.join_works(&store, &dir, &started.head, &together.works)? {
            Ok(commit) => commit,
            Err(apart) => {
                let at = known().find(|path| apart.iter().any(|(at, _)| at == path));
                return Ok(Some(Failure {
                    message: DO_NOT_JOIN.to_owned(),
                    at: at.map(str::to_owned),
                }));
            }
        };
        let place = TestPlace {
            id: &together.agent,
            dir: &dir,
            stop: &tests.stop,
        };
        let ran = self.run_test_at(&store, &commit, task, &place)?;
        if tests.stop.is_stopped() {
            return Err("the goal was stopped".to_owned());
        }
        Ok(match ran {
            Some(ran) => failure_together(&ran.run, &ran.path, known()),
            None => Some(no_crate(task)),
        })
    }

    /// Joins `works`, in order, on the commit `onto` of the user. Answers the
    /// new commit, which is on no branch, or the files that don't join.
    pub(crate) fn join_works(
        &self,
        store: &WorktreeStore,
        dir: &Path,
        onto: &str,
        works: &[Code],
    ) -> Result<Result<String, Vec<Held>>, String> {
        let reader = self.object_reader(store).map_err(|(_, err)| err)?;
        let mut joiner = self.joiner(reader).map_err(|(_, err)| err)?;
        let mut current = onto.to_owned();
        for work in works {
            let tip = work.tip.as_deref().ok_or("a work has no commit")?;
            let draft = TreeDraft::new(store, dir.join(INDEX_FILE)).map_err(|e| e.to_string())?;
            let held = join_into(&draft, &mut joiner, &current, None, (&work.base, tip))
                .map_err(|(_, err)| err)?;
            if !held.is_empty() {
                return Ok(Err(held));
            }
            current = draft
                .commit(&current, MESSAGE, &self.config.identity())
                .map_err(|err| err.to_string())?;
        }
        Ok(Ok(current))
    }

    fn remove_goal_tests(&self, tests: &GoalTests) -> Result<(), String> {
        if !tests.dir.exists() {
            return Ok(());
        }
        let store = open(self, &tests.root)?;
        for task in &tests.tasks {
            store
                .remove_scratch(&tests.dir.join(task).join(TREE_DIR))
                .map_err(|err| err.to_string())?;
        }
        delete(&tests.dir).map_err(|err| err.to_string())
    }
}

/// What does not change in the tests of a goal.
struct GoalTests {
    root: PathBuf,
    /// The ids of its tasks.
    tasks: Vec<String>,
    /// Holds a directory for each task.
    dir: PathBuf,
    stop: RunStop,
}

/// The files the plan names in `task`, which every agent may know of.
fn planned_paths(task: &Task) -> impl Iterator<Item = &str> {
    let items = task.owns.iter().chain([&task.test.file]);
    items.map(collective::plan::Item::path)
}
