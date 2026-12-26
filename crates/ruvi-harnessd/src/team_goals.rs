//! The goals that teams of agents work on (`docs/collective-design.md` §2
//! and §3, decision `0032`), kept in memory and in [`TeamFiles`], and how
//! `agent/list` tells them to the map.
//!
//! The words come from the plan the user approved and from test runs, so
//! they are data: hidden characters are made visible. The code of the
//! judging tests is never listed.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::plan::JudgingTest;
use collective::team::areas::{AreaError, Areas, WantedArea, take_place};
use collective::team::{GoalState, Team, TeamError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use ruvi_harness_sandbox::RunStop;

use crate::agent_activity::Changes;
use crate::chats::now;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;

#[path = "team_goals_clash.rs"]
mod clash;
#[path = "team_drafts.rs"]
mod drafts;
#[path = "team_goals_list.rs"]
mod list;

use self::clash::Clash;
pub use self::clash::{ClashWhy, Reviewed, Side};
use self::drafts::Draft;
pub use self::drafts::{DraftError, NewDraft};
use self::list::Others;

/// How a goal's id starts.
const ID_PREFIX: &str = "goal-";
/// Why a goal over its own limit is paused.
const OVER_LIMIT: &str = "the goal reached its token limit";
/// Why a goal is paused when the daemon started again.
const STARTED_AGAIN: &str = "the harness started again";

/// What a goal starts with.
#[derive(Debug)]
pub struct NewGoal {
    /// The project.
    pub repo_root: PathBuf,
    /// The agent of the config that works on it.
    pub backend: String,
    /// The plan and who works on it.
    pub team: Team,
    /// Most tokens all its agents may spend.
    pub max_tokens: Option<u64>,
    /// The area the user put it in.
    pub area: Option<String>,
}

/// An area that a goal uses, and the goal's place on that area's map.
#[derive(Debug, Serialize, Deserialize)]
struct UsedArea {
    id: String,
    place: u32,
}

/// A goal with its team, as its file keeps it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    /// The project.
    pub repo_root: PathBuf,
    /// The agent of the config that works on it.
    pub backend: String,
    /// The plan and who works on it.
    pub team: Team,
    max_tokens: Option<u64>,
    done_at: Option<u64>,
    stopped: bool,
    /// The areas it uses, the one the user chose first.
    #[serde(default)]
    areas: Vec<UsedArea>,
    /// Its place on the project's map, which shows it when it links areas or
    /// has none.
    #[serde(default)]
    place: Option<u32>,
    /// Whether that place was picked for it.
    #[serde(default)]
    chosen: bool,
    /// The area of each task that has one.
    #[serde(default)]
    task_areas: BTreeMap<String, String>,
    /// Ends the test of tasks together that runs.
    #[serde(skip)]
    tests: RunStop,
    /// The place of each task among those of the goal.
    #[serde(default)]
    task_places: BTreeMap<String, u32>,
}

impl Goal {
    /// A goal with no areas yet, and its tasks in the plan's order.
    fn new(repo_root: PathBuf, backend: String, team: Team, max_tokens: Option<u64>) -> Self {
        let ids = team.plan().tasks.iter().map(|task| task.id.clone());
        Self {
            repo_root,
            backend,
            task_places: ids.zip(1..).collect(),
            team,
            max_tokens,
            done_at: None,
            stopped: false,
            areas: Vec::new(),
            place: None,
            chosen: false,
            task_areas: BTreeMap::new(),
            tests: RunStop::default(),
        }
    }

    /// Whether nobody works on it any more, for good.
    #[must_use]
    pub const fn is_over(&self) -> bool {
        self.stopped || self.done_at.is_some()
    }

    /// Ends it. Its agents are closed by whoever calls this.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.tests.stop();
    }

    /// Tells the tests of its tasks together when it is stopped.
    #[must_use]
    pub fn tests(&self) -> RunStop {
        self.tests.clone()
    }

    /// The tasks that agents have, each with its agent.
    #[must_use]
    pub fn working(&self) -> Vec<(String, String)> {
        let tasks = self.team.plan().tasks.iter();
        let with_agent = tasks.filter_map(|task| {
            let agent = self.team.work(&task.id)?.agent()?;
            Some((task.id.clone(), agent.to_owned()))
        });
        with_agent.collect()
    }

    /// Whether agents work or may open by themselves.
    fn is_moving(&self) -> bool {
        let team = &self.team;
        team.paused().is_none()
            && !(team.ready().is_empty()
                && self.working().is_empty()
                && team.going_back().is_empty()
                && team.to_test_together().is_none())
    }

    /// Counts tokens spent on `task`, and pauses when they are too many.
    pub fn spent(&mut self, task: &str, tokens: u64) {
        self.team.spent(task, tokens);
        self.check_limit();
    }

    fn check_limit(&mut self) {
        if self.max_tokens.is_some_and(|max| self.team.tokens() >= max) {
            self.team.pause(OVER_LIMIT);
        }
    }

    /// Opens agents again, with a new limit when there is one.
    pub fn go_on(&mut self, max_tokens: Option<u64>) {
        self.max_tokens = max_tokens.or(self.max_tokens);
        self.team.go_on();
        self.check_limit();
    }

    /// The user accepted `task`.
    ///
    /// # Errors
    ///
    /// When it does not wait for a review.
    pub fn accept(&mut self, task: &str) -> Result<(), TeamError> {
        self.team.accept(task)?;
        if self.team.goal_state() == GoalState::Done {
            self.done_at = Some(now());
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Kept {
    /// How many goals there were.
    count: u64,
    goals: BTreeMap<String, Goal>,
    /// The plans that wait for the user, with ids of the same count.
    drafts: BTreeMap<String, Draft>,
    areas: ProjectAreas,
    /// Works of two goals that fail together.
    clashes: Vec<Clash>,
}

impl Kept {
    /// The goals on the maps of the project at `root`, drafts too.
    fn goals_of(&self, root: &Path) -> impl Iterator<Item = &Goal> {
        let root = root.to_path_buf();
        let drafts = self.drafts.values().map(Draft::goal);
        let goals = self.goals.values().chain(drafts);
        goals.filter(move |g| g.repo_root == root)
    }

    /// Gives `goal` its areas and a free place on each map that shows it.
    /// `chosen` is one of the project's areas.
    fn place(&self, goal: &mut Goal, chosen: Option<&str>) {
        let areas = self.areas.of(&goal.repo_root);
        goal.areas.clear();
        goal.task_areas.clear();
        goal.place = None;
        goal.chosen = false;
        let chosen = chosen.map(str::to_owned);
        let mut used: Vec<String> = chosen.clone().into_iter().collect();
        for task in &goal.team.plan().tasks {
            let by_files = task.owns.iter().find_map(|item| areas.of(item.path()));
            let Some(area) = by_files.map(|a| a.id.clone()).or_else(|| chosen.clone()) else {
                continue;
            };
            if !used.contains(&area) {
                used.push(area.clone());
            }
            goal.task_areas.insert(task.id.clone(), area);
        }
        for id in used {
            let others = self.goals_of(&goal.repo_root).flat_map(|g| &g.areas);
            let mut taken = others.filter(|a| a.id == id).map(|a| a.place).collect();
            let place = take_place(&mut taken);
            goal.areas.push(UsedArea { id, place });
        }
        // One area alone shows it on its own map.
        if goal.areas.len() != 1 {
            let mut taken: BTreeSet<u32> = areas.list().iter().map(|a| a.place).collect();
            taken.extend(self.goals_of(&goal.repo_root).filter_map(|g| g.place));
            goal.place = Some(take_place(&mut taken));
        }
    }
}

/// Every goal that the user has not read as finished yet.
#[derive(Clone, Debug)]
pub struct Goals {
    kept: Arc<Mutex<Kept>>,
    files: TeamFiles,
    changes: Arc<Changes>,
}

impl Goals {
    /// No goals. What changes is told to `changes` and kept in `files`.
    #[must_use]
    pub fn new(changes: Arc<Changes>, files: TeamFiles, areas: ProjectAreas) -> Self {
        let kept = Kept {
            count: 0,
            goals: BTreeMap::new(),
            drafts: BTreeMap::new(),
            areas,
            clashes: Vec::new(),
        };
        Self {
            kept: Arc::new(Mutex::new(kept)),
            files,
            changes,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the areas and the goals back from their files, once, before any is added.
    /// Those that would go on by themselves are paused: the user may not be
    /// there, and agents cost tokens. Returns their ids.
    ///
    /// # Errors
    ///
    /// When the files can't be read. One that is damaged only stays out.
    pub fn load(&self) -> io::Result<Vec<String>> {
        let mut kept = self.lock();
        kept.areas.load()?;
        self.files.tidy()?;
        self.load_drafts(&mut kept)?;
        for (id, goal) in self.files.load::<Goal>()? {
            let Some(number) = number(&id) else {
                continue;
            };
            kept.count = kept.count.max(number);
            // Approved just before the daemon ended.
            if kept.drafts.remove(&id).is_some() {
                self.delete_draft(&id);
            }
            match goal {
                Ok(mut goal) => {
                    if goal.is_moving() {
                        goal.team.pause(STARTED_AGAIN);
                    }
                    kept.goals.insert(id, goal);
                }
                Err(err) => eprintln!("ruvi-harnessd: the team of `{id}` is not read: {err}"),
            }
        }
        Ok(kept.goals.keys().cloned().collect())
    }

    /// Deletes the goals that did not change for the days they are kept.
    ///
    /// # Errors
    ///
    /// When a file can't be deleted.
    pub fn tidy(&self) -> io::Result<()> {
        let mut kept = self.lock();
        let mut gone = self.files.tidy()?;
        kept.goals.retain(|id, _| !gone.contains(id));
        let drafts = self.files.drafts().tidy()?;
        kept.drafts.retain(|id, _| !drafts.contains(id));
        gone.extend(drafts);
        drop(kept);
        if !gone.is_empty() {
            self.changes.tell();
        }
        Ok(())
    }

    /// Keeps `goal` in its file, or deletes that of one the user stopped. A
    /// team goes on when its file can't be written.
    fn save(&self, id: &str, goal: &Goal) {
        let saved = if goal.stopped {
            self.files.delete(id)
        } else {
            self.files.save(id, goal)
        };
        if let Err(err) = saved {
            eprintln!("ruvi-harnessd: the team of `{id}` is not saved: {err}");
        }
    }

    /// The areas of the project at `root`.
    #[must_use]
    pub fn areas(&self, root: &Path) -> Areas {
        self.lock().areas.of(root)
    }

    /// Every area, for `agent/list`.
    #[must_use]
    pub fn list_areas(&self) -> Vec<Value> {
        self.lock().areas.list()
    }

    /// Makes the areas of the project at `root` like `wanted`. Goals keep
    /// the areas they started with, so one that has a goal can't go.
    ///
    /// # Errors
    ///
    /// Why they can't be like that, or can't be written.
    pub fn set_areas(&self, root: &Path, wanted: Vec<WantedArea>) -> Result<Areas, String> {
        let mut kept = self.lock();
        let used = kept.goals_of(root).flat_map(|g| &g.areas);
        let in_use: BTreeSet<String> = used.map(|area| area.id.clone()).collect();
        let taken = kept.goals_of(root).filter_map(|g| g.place).collect();
        let areas = kept.areas.of(root).changed(wanted, &in_use, taken);
        let areas = areas.map_err(|err| err.to_string())?;
        let set = kept.areas.set(root, areas.clone());
        set.map_err(|err| err.to_string())?;
        drop(kept);
        self.changes.tell();
        Ok(areas)
    }

    /// Keeps a goal, and returns its id.
    ///
    /// # Errors
    ///
    /// When the project has not the area it should go in.
    pub fn add(&self, new: NewGoal) -> Result<String, AreaError> {
        let mut kept = self.lock();
        let mut goal = Goal::new(new.repo_root, new.backend, new.team, new.max_tokens);
        let areas = kept.areas.of(&goal.repo_root);
        if new.area.as_ref().is_some_and(|id| areas.get(id).is_none()) {
            return Err(AreaError::Unknown);
        }
        kept.place(&mut goal, new.area.as_deref());
        kept.count += 1;
        let id = format!("{ID_PREFIX}{}", kept.count);
        self.save(&id, &goal);
        kept.goals.insert(id.clone(), goal);
        drop(kept);
        self.changes.tell();
        Ok(id)
    }

    /// What `look` says of goal `id`, when there is one.
    pub fn look<T>(&self, id: &str, look: impl FnOnce(&Goal) -> T) -> Option<T> {
        self.lock().goals.get(id).map(look)
    }

    /// The goal in which `agent`, of the project at `root`, has a task now.
    #[must_use]
    pub fn of_agent(&self, root: &Path, agent: &str) -> Option<String> {
        let kept = self.lock();
        let its = |goal: &Goal| {
            !goal.is_over() && goal.repo_root == root && goal.team.task_of(agent).is_some()
        };
        let mut goals = kept.goals.iter();
        goals.find(|(_, goal)| its(goal)).map(|(id, _)| id.clone())
    }

    /// Whether `agent` of `root` has a task of a goal, also while it waits
    /// for others or for the review.
    #[must_use]
    pub fn have_agent(&self, root: &Path, agent: &str) -> bool {
        let kept = self.lock();
        let mut goals = kept.goals_of(root);
        goals.any(|goal| !goal.is_over() && goal.team.has_agent(agent))
    }

    /// The test that judged the work of `agent` of `root`, while that work
    /// waits for the user's review.
    #[must_use]
    pub fn judged_by(&self, root: &Path, agent: &str) -> Option<JudgingTest> {
        let kept = self.lock();
        let mut goals = kept.goals.values();
        goals.find_map(|goal| {
            let its = !goal.is_over() && goal.repo_root == root;
            its.then(|| goal.team.judged_by(agent)).flatten().cloned()
        })
    }

    /// Changes goal `id`, when there is one, and tells it.
    pub fn change<T>(&self, id: &str, change: impl FnOnce(&mut Goal) -> T) -> Option<T> {
        // Saved under the lock, so an older state never comes last.
        let changed = self.lock().goals.get_mut(id).map(|goal| {
            let changed = change(goal);
            self.save(id, goal);
            changed
        });
        if changed.is_some() {
            self.changes.tell();
        }
        changed
    }

    /// The user read that goal `id`, or every goal, is over: it goes. One
    /// that still runs stays. Returns those that went.
    pub fn read(&self, id: Option<&str>) -> Vec<String> {
        let mut kept = self.lock();
        let read = |(its, goal): (&String, &Goal)| {
            (goal.is_over() && id.is_none_or(|id| id == its)).then(|| its.clone())
        };
        let gone: Vec<String> = kept.goals.iter().filter_map(read).collect();
        kept.goals.retain(|id, _| !gone.contains(id));
        for id in &gone {
            if let Err(err) = self.files.delete(id) {
                eprintln!("ruvi-harnessd: the team of `{id}` is not deleted: {err}");
            }
        }
        drop(kept);
        if !gone.is_empty() {
            self.changes.tell();
        }
        gone
    }

    /// Every goal, for `agent/list`.
    #[must_use]
    pub fn list(&self) -> Vec<Value> {
        let kept = self.lock();
        let goals = kept.goals.iter().map(|(id, goal)| {
            goal.to_json(id, |task| Others {
                clashes: kept.clashes_json(id, task),
                waits_for: kept.waits_for_json(id, task),
            })
        });
        let drafts = kept.drafts.iter().map(|(id, draft)| draft.to_json(id));
        goals.chain(drafts).collect()
    }
}

/// The number in the id of a goal.
fn number(id: &str) -> Option<u64> {
    id.strip_prefix(ID_PREFIX)?.parse().ok()
}
#[path = "team_goals_places.rs"]
mod places;
#[path = "team_goals_queue.rs"]
mod queue;

#[cfg(test)]
#[path = "team_goals_places_tests.rs"]
mod places_tests;
#[cfg(test)]
#[path = "team_goals_tests.rs"]
mod tests;
