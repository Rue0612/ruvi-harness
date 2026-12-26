//! The plans that agents proposed and that wait for the user (decision
//! `0038`). The map shows each one as a goal in the state `draft`.
//!
//! They are apart from the goals that run, so nothing that opens agents can
//! see one. A draft becomes a goal only in [`Goals::approve`], which names
//! the hash of the text the user read.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use collective::plan::{Contract, LineProblem, Plan, Task};
use collective::team::Team;
use collective::team::areas::take_place;

use super::{Goal, Goals, ID_PREFIX, Kept, number};
use crate::hidden_chars::{show_hidden, show_hidden_lines};
use crate::review::hex;

/// Most plans of one agent that wait at the same time.
const MAX_WAITING: usize = 5;
/// The state of a draft and of its tasks.
const DRAFT: &str = "draft";

/// A plan that an agent proposes.
#[derive(Debug)]
pub struct NewDraft {
    /// The project.
    pub repo_root: PathBuf,
    /// The agent of the config that will work on it.
    pub backend: String,
    /// The agent that wrote it.
    pub by: String,
    /// The whole text.
    pub text: String,
}

/// Why something can't be done with a draft.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DraftError {
    #[error("no plan `{0}` waits for the user")]
    Unknown(String),
    #[error("the plan changed since you read it: read it again")]
    Changed,
    #[error("the plan is not valid")]
    Invalid(Vec<LineProblem>),
    #[error("the plan has no other text to go back to")]
    NoOther,
    #[error("{MAX_WAITING} of your plans wait for the user already")]
    TooMany,
    #[error("you work on a task of a team: finish it, and leave new plans to the user")]
    HasTask,
}

/// One text of a plan, with the places of its cards.
#[derive(Debug, Serialize, Deserialize)]
struct Version {
    text: String,
    /// The goal it becomes. No agent works on it.
    goal: Goal,
}

/// A plan that waits for the user.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Draft {
    /// The agent that wrote it.
    by: String,
    now: Version,
    /// The text before the last change.
    before: Option<Version>,
}

impl Version {
    /// Checks the text: a team that runs is always the one its text says.
    fn new(new: &NewDraft) -> Result<Self, DraftError> {
        let plan = Plan::read(&new.text).map_err(DraftError::Invalid)?;
        // It passed every check already.
        let team = Team::new(plan).map_err(|_| DraftError::Invalid(Vec::new()))?;
        Ok(Self {
            text: new.text.clone(),
            goal: Goal::new(new.repo_root.clone(), new.backend.clone(), team, None),
        })
    }

    fn plan(&self) -> &Plan {
        self.goal.team.plan()
    }

    fn hash(&self) -> String {
        text_hash(&self.text)
    }

    /// Keeps the place of every card that `old` has too.
    fn stay_like(&mut self, old: &Self) {
        let (goal, old) = (&mut self.goal, &old.goal);
        for area in &mut goal.areas {
            if let Some(was) = old.areas.iter().find(|was| was.id == area.id) {
                area.place = was.place;
            }
        }
        if goal.place.is_some() && old.place.is_some() {
            goal.place = old.place;
        }
        let kept: BTreeMap<String, u32> = goal
            .task_places
            .keys()
            .filter_map(|id| Some((id.clone(), *old.task_places.get(id)?)))
            .collect();
        let mut taken: BTreeSet<u32> = kept.values().copied().collect();
        let tasks = &goal.team.plan().tasks;
        let places = tasks.iter().map(|task| {
            let place = kept.get(&task.id).copied();
            let place = place.unwrap_or_else(|| take_place(&mut taken));
            (task.id.clone(), place)
        });
        goal.task_places = places.collect();
    }
}

impl Draft {
    pub(super) const fn goal(&self) -> &Goal {
        &self.now.goal
    }

    /// Whether its text still says the goal it has: it is so unless its file
    /// was changed.
    pub(super) fn is_whole(&self) -> bool {
        let whole = |version: &Version| {
            Plan::from_toml(&version.text).is_ok_and(|plan| &plan == version.plan())
        };
        whole(&self.now) && self.before.as_ref().is_none_or(whole)
    }

    /// How `agent/list` tells it: a goal like the others, with a hash for
    /// each page the user reads.
    pub(super) fn to_json(&self, id: &str) -> Value {
        let mut goal = self.now.goal.to_json(id);
        let plan = self.now.plan();
        let before = self.before.as_ref().map(Version::plan);
        goal["state"] = json!(DRAFT);
        goal["by"] = json!(self.by);
        goal["hash"] = json!(self.now.hash());
        goal["pageHash"] = json!(goal_hash(plan));
        goal["canUndo"] = json!(before.is_some());
        goal["gone"] = json!(self.gone());
        if let Some(tasks) = goal["tasks"].as_array_mut() {
            for (listed, task) in tasks.iter_mut().zip(&plan.tasks) {
                let hash = task_hash(plan, task);
                let was = before.and_then(|old| {
                    let old_task = old.tasks.iter().find(|t| t.id == task.id)?;
                    Some(task_hash(old, old_task))
                });
                listed["state"] = json!(DRAFT);
                listed["changed"] = json!(before.is_some() && was.as_ref() != Some(&hash));
                listed["hash"] = json!(hash);
            }
        }
        goal
    }

    /// The tasks that the last change took away, each with the task that has
    /// its code now.
    fn gone(&self) -> Vec<Value> {
        let Some(before) = &self.before else {
            return Vec::new();
        };
        let now = &self.now.plan().tasks;
        let gone = before.plan().tasks.iter();
        let gone = gone.filter(|old| now.iter().all(|task| task.id != old.id));
        gone.map(|old| {
            let has_its = |task: &&Task| {
                let mut pairs = task
                    .owns
                    .iter()
                    .flat_map(|a| old.owns.iter().map(move |b| (a, b)));
                pairs.any(|(a, b)| a.overlaps(b))
            };
            json!({
                "id": old.id,
                "place": before.goal.task_places.get(&old.id),
                "into": now.iter().find(has_its).map(|task| &task.id),
            })
        })
        .collect()
    }
}

fn text_hash(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// Changes with anything on the page of the whole plan.
fn goal_hash(plan: &Plan) -> String {
    let who = |c: &Contract| {
        let has = |names: &[String]| names.contains(&c.name);
        let tasks = || plan.tasks.iter();
        let by = tasks().filter(|t| has(&t.provides)).map(|t| &t.id);
        let used = tasks().filter(|t| has(&t.needs)).map(|t| &t.id);
        json!([by.collect::<Vec<_>>(), used.collect::<Vec<_>>()])
    };
    let who: Vec<Value> = plan.contracts.iter().map(who).collect();
    let spans = plan.spans();
    let page = json!([plan.goal, plan.conventions, plan.contracts, who, spans]);
    text_hash(&page.to_string())
}

/// Changes with anything on the page of `task`.
fn task_hash(plan: &Plan, task: &Task) -> String {
    let named = |c: &&Contract| task.provides.contains(&c.name) || task.needs.contains(&c.name);
    let contracts = plan.contracts.iter().filter(named);
    let contracts = contracts.map(|c| {
        let by = plan.tasks.iter().find(|t| t.provides.contains(&c.name));
        json!([c, by.map(|t| &t.id)])
    });
    let page = json!([task, contracts.collect::<Vec<_>>()]);
    text_hash(&page.to_string())
}

/// The whole plan for its pages, with hidden characters made visible.
fn plan_json(plan: &Plan) -> Value {
    let spans = plan.spans();
    let contracts = plan.contracts.iter().map(|c| {
        json!({
            "name": c.name,
            "item": c.item,
            "signature": show_hidden_lines(&c.signature),
        })
    });
    let tasks = plan.tasks.iter().map(|task| {
        json!({
            "id": task.id,
            "goal": show_hidden(&task.goal),
            "size": task.size,
            "owns": task.owns,
            "provides": task.provides,
            "needs": task.needs,
            "after": task.after,
            "test": {
                "file": task.test.file,
                "name": task.test.name,
                "code": show_hidden_lines(&task.test.code),
            },
            "span": spans.get(task.id.as_str()),
        })
    });
    json!({
        "goal": show_hidden(&plan.goal),
        "conventions": plan.conventions.iter().map(|c| show_hidden(c)).collect::<Vec<_>>(),
        "contracts": contracts.collect::<Vec<_>>(),
        "tasks": tasks.collect::<Vec<_>>(),
        "atOnce": plan.shape().at_once,
    })
}

impl Kept {
    fn draft(&self, id: &str, hash: &str) -> Result<&Draft, DraftError> {
        let draft = self.drafts.get(id);
        let draft = draft.ok_or_else(|| DraftError::Unknown(show_hidden(id)))?;
        if draft.now.hash() == hash {
            Ok(draft)
        } else {
            Err(DraftError::Changed)
        }
    }

    /// The draft `old` with `next` as its text. `old` must not be kept any
    /// more, so its own cards don't take the places of the new ones.
    fn follow(&self, old: Draft, mut next: Version) -> Draft {
        self.place(&mut next.goal, None);
        next.stay_like(&old.now);
        Draft {
            by: old.by,
            now: next,
            before: Some(old.now),
        }
    }

    /// Whether `agent` has a task of a goal of the project at `root`.
    fn has_task(&self, root: &Path, agent: &str) -> bool {
        let mut goals = self.goals.values().filter(|goal| goal.repo_root == root);
        goals.any(|goal| {
            let mut tasks = goal.team.plan().tasks.iter();
            tasks.any(|task| {
                let work = goal.team.work(&task.id);
                work.is_some_and(|w| w.agent().or_else(|| w.in_review()) == Some(agent))
            })
        })
    }
}

impl Goals {
    /// Keeps the plan that an agent proposes, for the user to read. With
    /// `replaces`, it is the next text of that draft, which must be the
    /// agent's own. Returns its id.
    ///
    /// # Errors
    ///
    /// Why it can't be kept.
    pub fn propose(&self, new: &NewDraft, replaces: Option<&str>) -> Result<String, DraftError> {
        let mut version = Version::new(new)?;
        let mut kept = self.lock();
        if kept.has_task(&new.repo_root, &new.by) {
            return Err(DraftError::HasTask);
        }
        let is_its = |d: &Draft| d.by == new.by && d.goal().repo_root == new.repo_root;
        let (id, draft) = if let Some(id) = replaces {
            let old = kept.drafts.get(id).filter(|draft| is_its(draft));
            // Another agent's stays as it was.
            old.ok_or_else(|| DraftError::Unknown(show_hidden(id)))?;
            let old = kept.drafts.remove(id).ok_or(DraftError::Changed)?;
            (id.to_owned(), kept.follow(old, version))
        } else {
            if kept.drafts.values().filter(|d| is_its(d)).count() >= MAX_WAITING {
                return Err(DraftError::TooMany);
            }
            kept.count += 1;
            kept.place(&mut version.goal, None);
            let draft = Draft {
                by: new.by.clone(),
                now: version,
                before: None,
            };
            (format!("{ID_PREFIX}{}", kept.count), draft)
        };
        self.save_draft(&id, &draft);
        kept.drafts.insert(id.clone(), draft);
        drop(kept);
        self.changes.tell();
        Ok(id)
    }

    /// The plan of `id`, for its pages. A draft also has its text, the hash
    /// that an answer to it must name, and those of its pages, as `agent/list`
    /// has them.
    #[must_use]
    pub fn plan(&self, id: &str) -> Option<Value> {
        let kept = self.lock();
        if let Some(draft) = kept.drafts.get(id) {
            let mut plan = plan_json(draft.now.plan());
            plan["text"] = json!(draft.now.text);
            plan["hash"] = json!(draft.now.hash());
            let pages = draft.now.plan();
            plan["pageHash"] = json!(goal_hash(pages));
            if let Some(tasks) = plan["tasks"].as_array_mut() {
                for (page, task) in tasks.iter_mut().zip(&pages.tasks) {
                    page["hash"] = json!(task_hash(pages, task));
                }
            }
            return Some(plan);
        }
        kept.goals.get(id).map(|goal| plan_json(goal.team.plan()))
    }

    /// What `look` says of the goal that draft `id` becomes.
    ///
    /// # Errors
    ///
    /// When there is no such draft, or its text is not that of `hash`.
    pub fn look_at_draft<T>(
        &self,
        id: &str,
        hash: &str,
        look: impl FnOnce(&Goal) -> T,
    ) -> Result<T, DraftError> {
        Ok(look(self.lock().draft(id, hash)?.goal()))
    }

    /// The user said yes to the text of `hash`: the draft becomes a goal with
    /// the same id and places.
    ///
    /// # Errors
    ///
    /// When there is no such draft, or its text is another one now.
    pub fn approve(&self, id: &str, hash: &str, max_tokens: Option<u64>) -> Result<(), DraftError> {
        let mut kept = self.lock();
        kept.draft(id, hash)?;
        let Some(draft) = kept.drafts.remove(id) else {
            return Err(DraftError::Unknown(show_hidden(id)));
        };
        let mut goal = draft.now.goal;
        goal.max_tokens = max_tokens;
        // Written before the draft goes, so a crash between them loses nothing.
        self.save(id, &goal);
        self.delete_draft(id);
        kept.goals.insert(id.to_owned(), goal);
        drop(kept);
        self.changes.tell();
        Ok(())
    }

    /// The user writes the next text of a draft. Returns its hash.
    ///
    /// # Errors
    ///
    /// When there is no such draft, its text is another one now, or the new
    /// one is not a good plan.
    pub fn rewrite(&self, id: &str, hash: &str, text: &str) -> Result<String, DraftError> {
        let mut kept = self.lock();
        let draft = kept.draft(id, hash)?;
        let next = Version::new(&NewDraft {
            repo_root: draft.goal().repo_root.clone(),
            backend: draft.goal().backend.clone(),
            by: draft.by.clone(),
            text: text.to_owned(),
        })?;
        let hash = next.hash();
        let old = kept.drafts.remove(id).ok_or(DraftError::Changed)?;
        let draft = kept.follow(old, next);
        self.save_draft(id, &draft);
        kept.drafts.insert(id.to_owned(), draft);
        drop(kept);
        self.changes.tell();
        Ok(hash)
    }

    /// Goes back to the text before the last change, once. Returns its hash.
    ///
    /// # Errors
    ///
    /// When there is no such draft, its text is another one now, or it has no
    /// other.
    pub fn undo(&self, id: &str, hash: &str) -> Result<String, DraftError> {
        let mut kept = self.lock();
        if kept.draft(id, hash)?.before.is_none() {
            return Err(DraftError::NoOther);
        }
        let mut old = kept.drafts.remove(id).ok_or(DraftError::Changed)?;
        let before = old.before.take().ok_or(DraftError::NoOther)?;
        // Placed again: another goal may have taken a place it had.
        let mut draft = kept.follow(old, before);
        draft.before = None;
        let hash = draft.now.hash();
        self.save_draft(id, &draft);
        kept.drafts.insert(id.to_owned(), draft);
        drop(kept);
        self.changes.tell();
        Ok(hash)
    }

    /// The user said no: the draft goes, also from the disk.
    ///
    /// # Errors
    ///
    /// When there is no such draft, or its text is another one now.
    pub fn refuse(&self, id: &str, hash: &str) -> Result<(), DraftError> {
        let mut kept = self.lock();
        kept.draft(id, hash)?;
        kept.drafts.remove(id);
        self.delete_draft(id);
        drop(kept);
        self.changes.tell();
        Ok(())
    }

    /// Takes the drafts back from their files.
    pub(super) fn load_drafts(&self, kept: &mut Kept) -> io::Result<()> {
        let files = self.files.drafts();
        files.tidy()?;
        for (id, draft) in files.load::<Draft>()? {
            let Some(number) = number(&id) else {
                continue;
            };
            kept.count = kept.count.max(number);
            match draft {
                Ok(draft) if draft.is_whole() => {
                    kept.drafts.insert(id, draft);
                }
                Ok(_) => eprintln!("ruvi-harnessd: the plan `{id}` is not the one that was saved"),
                Err(err) => eprintln!("ruvi-harnessd: the plan `{id}` is not read: {err}"),
            }
        }
        Ok(())
    }

    fn save_draft(&self, id: &str, draft: &Draft) {
        if let Err(err) = self.files.drafts().save(id, draft) {
            eprintln!("ruvi-harnessd: the plan `{id}` is not saved: {err}");
        }
    }

    pub(super) fn delete_draft(&self, id: &str) {
        if let Err(err) = self.files.drafts().delete(id) {
            eprintln!("ruvi-harnessd: the plan `{id}` is not deleted: {err}");
        }
    }
}

#[cfg(test)]
#[path = "team_drafts_tests.rs"]
mod tests;
