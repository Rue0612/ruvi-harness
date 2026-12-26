//! Joins the works of two goals that wait for the user's review, on a scratch
//! copy of the harness, and runs the judging test of each there (decision
//! `0048`). It only tells the map: no agent hears of it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::thread;

use collective::plan::Task;
use collective::team::Code;
use ruvi_harness_sandbox::RunStop;

use crate::supervisor::Supervisor;
use crate::supervisor_team_run::LONGEST_WAIT;
use crate::supervisor_team_test::{TREE_DIR, TestPlace, open};
use crate::team_goals::{ClashWhy, Reviewed, Side};
use crate::team_judge::failure_together;
use crate::worktrees::{WorktreeStore, project_key};

/// Directory under the daemon's data directory for these tests: one for each
/// project and goal in it.
const CLASHES_DIR: &str = "team-clashes";
/// In that of a goal, where both works are, and where each one is alone. They
/// share no build, so what one leaves can't reach the test of the other.
const BOTH_DIR: &str = "both";
const ALONE_DIRS: [&str; 2] = ["older", "newer"];

/// Where the works of a goal are tested with those of others.
struct Bench {
    store: WorktreeStore,
    dir: PathBuf,
    /// Ends the test that runs.
    stop: RunStop,
}

impl Supervisor {
    /// Tests the works of `goal` with those of older goals, each time one
    /// waits for the review, until the goal is over.
    pub(crate) fn test_goal_with_others(&self, goal: &str) {
        let known = self
            .goals
            .look(goal, |goal| (goal.repo_root.clone(), goal.tests()));
        let Some((root, stop)) = known else {
            return;
        };
        let (supervisor, goal) = (self.clone(), goal.to_owned());
        thread::spawn(move || {
            let store = match open(&supervisor, &root) {
                Ok(store) => store,
                Err(err) => {
                    eprintln!("ruvi-harnessd: `{goal}` is not tested with other goals: {err}");
                    return;
                }
            };
            let data = supervisor.collective.data_dir();
            let bench = Bench {
                dir: data.join(CLASHES_DIR).join(project_key(&root)).join(&goal),
                store,
                stop,
            };
            // What a daemon that was cut left.
            bench.clear();
            supervisor.find_clashes(&goal, &bench);
        });
    }

    fn find_clashes(&self, goal: &str, bench: &Bench) {
        let mut tested = HashSet::new();
        loop {
            let seen = self.agents.changes().count();
            for side in self.goals.clashing(goal) {
                // One whose branch is gone can't have changed.
                if let Ok(tip) = bench.tip(&side.agent) {
                    self.goals.moved(&side, &tip);
                }
            }
            let Some(pairs) = self.goals.pairs(goal) else {
                return;
            };
            let next = pairs.into_iter().find_map(|pair| {
                let pair = bench.as_they_are(pair)?;
                let sides = pair.each_ref().map(Reviewed::side);
                (!tested.contains(&sides)).then_some((pair, sides))
            });
            let Some((pair, sides)) = next else {
                self.agents.changes().wait(seen, LONGEST_WAIT);
                continue;
            };
            let clash = self.clash_of(bench, &pair);
            bench.clear();
            match clash {
                Ok(Some(why)) => self.goals.clash(sides.clone(), why),
                Ok(None) => {}
                Err(why) => self.untested(&sides, &why),
            }
            tested.insert(sides);
        }
    }

    /// A test that could not run says nothing about the works.
    fn untested(&self, [older, newer]: &[Side; 2], why: &str) {
        if self
            .goals
            .look(&newer.goal, crate::team_goals::Goal::is_over)
            == Some(false)
        {
            eprintln!(
                "ruvi-harnessd: `{}` and `{}` are not tested together: {why}",
                older.agent, newer.agent
            );
        }
    }

    /// What goes wrong when both works are in the user's saved files, and
    /// doesn't when only one of them is.
    fn clash_of(&self, bench: &Bench, pair: &[Reviewed; 2]) -> Result<Option<ClashWhy>, String> {
        let files = self
            .saved_start(&bench.store)
            .map_err(|err| err.to_string())?;
        let join = |dir: &str, works: &[Code]| {
            let joined = self.join_works(&bench.store, &bench.dir.join(dir), &files, works)?;
            Ok::<_, String>(joined.ok())
        };
        let works: Vec<Code> = pair.iter().flat_map(|work| work.works.clone()).collect();
        let both = join(BOTH_DIR, &works)?;
        let mut alone = Vec::new();
        for (work, dir) in pair.iter().zip(ALONE_DIRS) {
            // It doesn't even fit what the user has now: its review says so.
            let Some(commit) = join(dir, &work.works)? else {
                return Ok(None);
            };
            alone.push((work, dir, commit));
        }
        let Some(both) = both else {
            return Ok(Some(ClashWhy::SameCode));
        };
        for (work, dir, commit) in alone {
            if !self.passes(bench, BOTH_DIR, &both, work)?
                && self.passes(bench, dir, &commit, work)?
            {
                return Ok(Some(ClashWhy::Fails));
            }
        }
        Ok(None)
    }

    /// Whether the test that judged `work` passes on `commit`.
    fn passes(
        &self,
        bench: &Bench,
        dir: &str,
        commit: &str,
        work: &Reviewed,
    ) -> Result<bool, String> {
        let task: &Task = &work.task;
        let place = TestPlace {
            id: &work.agent,
            dir: &bench.dir.join(dir),
            stop: &bench.stop,
        };
        let ran = self.run_test_at(&bench.store, commit, task, &place)?;
        if bench.stop.is_stopped() {
            return Err("the goal was stopped".to_owned());
        }
        let no_paths = std::iter::empty;
        Ok(ran.is_some_and(|ran| failure_together(&ran.run, &ran.path, no_paths()).is_none()))
    }
}

impl Bench {
    /// Where the work of `agent` is now.
    fn tip(&self, agent: &str) -> Result<String, String> {
        let range = self.store.review_range(agent);
        range.map(|range| range.tip).map_err(|err| err.to_string())
    }

    /// `pair` with what the user had its agents change after their tests
    /// passed. `None` when the branch of one is gone.
    fn as_they_are(&self, mut pair: [Reviewed; 2]) -> Option<[Reviewed; 2]> {
        for work in &mut pair {
            let tip = self.tip(&work.agent).ok()?;
            work.works.last_mut()?.tip = Some(tip);
        }
        Some(pair)
    }

    /// Removes the copies and the builds.
    fn clear(&self) {
        if let Err(err) = self.remove() {
            let dir = self.dir.display();
            eprintln!("ruvi-harnessd: the test copies in {dir} are not removed: {err}");
        }
    }

    fn remove(&self) -> Result<(), String> {
        if !self.dir.exists() {
            return Ok(());
        }
        for dir in ALONE_DIRS.into_iter().chain([BOTH_DIR]) {
            let tree: &Path = &self.dir.join(dir).join(TREE_DIR);
            self.store
                .remove_scratch(tree)
                .map_err(|err| err.to_string())?;
        }
        std::fs::remove_dir_all(&self.dir).map_err(|err| err.to_string())
    }
}
