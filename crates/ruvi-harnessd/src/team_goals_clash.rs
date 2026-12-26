//! Works of two goals that pass alone and fail together (decision `0048`).
//! Kept only in memory: the tests run again after a restart.

use std::path::Path;

use collective::plan::Task;
use collective::team::Code;
use serde_json::{Value, json};

use super::{Goal, Goals, Kept, number};
use crate::hidden_chars::show_hidden;

/// A work that waits for the user's review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reviewed {
    /// Its goal.
    pub goal: String,
    /// Its task.
    pub task: Task,
    /// Who did it.
    pub agent: String,
    /// The commits to join, in order: those of the tasks it uses and, last,
    /// its own.
    pub works: Vec<Code>,
}

impl Reviewed {
    /// What tells this work from an older one of the same task.
    #[must_use]
    pub fn side(&self) -> Side {
        let tip = self.works.last().and_then(|code| code.tip.clone());
        Side {
            goal: self.goal.clone(),
            task: self.task.id.clone(),
            agent: self.agent.clone(),
            tip: tip.unwrap_or_default(),
        }
    }
}

/// One of the two works of a clash.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Side {
    /// Its goal.
    pub goal: String,
    /// Its task.
    pub task: String,
    /// Who did it.
    pub agent: String,
    /// The commit that was tested.
    pub tip: String,
}

/// What goes wrong when two works are joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClashWhy {
    /// The test of one of them fails.
    Fails,
    /// Both changed the same code, so they don't join.
    SameCode,
}

#[derive(Debug)]
pub(super) struct Clash {
    sides: [Side; 2],
    why: ClashWhy,
}

impl Kept {
    /// Whether the work of `side` waits for the review.
    fn is_reviewed(&self, side: &Side) -> bool {
        let goal = self.goals.get(&side.goal).filter(|goal| !goal.is_over());
        let work = goal.and_then(|goal| goal.team.work(&side.task));
        work.is_some_and(|work| work.in_review() == Some(&side.agent))
    }

    /// Whether the user accepted the work of `side`.
    fn is_accepted(&self, side: &Side) -> bool {
        let goal = self.goals.get(&side.goal).filter(|goal| !goal.stopped);
        let work = goal.and_then(|goal| goal.team.work(&side.task));
        work.is_some_and(|work| work.done_by() == Some(&side.agent))
    }

    /// Whether a clash of `mine` with `other` still tells the user something.
    fn matters(&self, mine: &Side, other: &Side) -> bool {
        self.is_reviewed(mine) && (self.is_reviewed(other) || self.is_accepted(other))
    }

    /// What the card of `task` in goal `id` says about works of other goals.
    pub(super) fn clashes_json(&self, id: &str, task: &str) -> Vec<Value> {
        let clashes = self.clashes.iter().filter_map(|clash| {
            let [one, two] = &clash.sides;
            let (mine, other) = if one.goal == id {
                (one, two)
            } else {
                (two, one)
            };
            if mine.goal != id || mine.task != task || !self.matters(mine, other) {
                return None;
            }
            let goal = self.goals.get(&other.goal)?;
            Some(json!({
                "goal": other.goal,
                "name": show_hidden(&goal.team.plan().goal),
                "task": other.task,
                "why": match clash.why {
                    ClashWhy::Fails => "fails",
                    ClashWhy::SameCode => "same_code",
                },
            }))
        });
        clashes.collect()
    }
}

/// The works of goal `id` that wait for the review.
fn reviewed(id: &str, goal: &Goal) -> Vec<Reviewed> {
    let works = goal.team.reviewed().into_iter().filter_map(|work| {
        Some(Reviewed {
            goal: id.to_owned(),
            task: goal.team.plan().task(&work.task)?.clone(),
            agent: work.agent,
            works: work.works,
        })
    });
    works.collect()
}

impl Goals {
    /// Each work of goal `id` that waits for the review with each one of an
    /// older goal of the project, that one first. `None` when goal `id` is
    /// over.
    #[must_use]
    pub fn pairs(&self, id: &str) -> Option<Vec<[Reviewed; 2]>> {
        let kept = self.lock();
        let goal = kept.goals.get(id).filter(|goal| !goal.is_over())?;
        let mine = reviewed(id, goal);
        if mine.is_empty() {
            return Some(Vec::new());
        }
        let older = kept.goals.iter().filter(|(other_id, other)| {
            other.repo_root == goal.repo_root && !other.is_over() && number(other_id) < number(id)
        });
        let theirs = older.flat_map(|(other_id, other)| reviewed(other_id, other));
        let pairs =
            theirs.flat_map(|other| mine.iter().map(move |mine| [other.clone(), mine.clone()]));
        Some(pairs.collect())
    }

    /// Two works fail together. Both cards say so while it matters.
    pub fn clash(&self, sides: [Side; 2], why: ClashWhy) {
        let mut kept = self.lock();
        kept.clashes.push(Clash { sides, why });
        let mut clashes = std::mem::take(&mut kept.clashes);
        clashes.retain(
            |Clash {
                 sides: [one, two], ..
             }| { kept.matters(one, two) || kept.matters(two, one) },
        );
        kept.clashes = clashes;
        drop(kept);
        self.changes.tell();
    }

    /// The works of goal `id` that fail with others.
    #[must_use]
    pub fn clashing(&self, id: &str) -> Vec<Side> {
        let kept = self.lock();
        let sides = kept.clashes.iter().flat_map(|clash| &clash.sides);
        sides.filter(|side| side.goal == id).cloned().collect()
    }

    /// The commits, from the first to the second, of each work that the user
    /// accepted and that fails with the one of `agent` in the project at
    /// `root`, which still waits for the review.
    #[must_use]
    pub fn accepted_clashes(&self, root: &Path, agent: &str) -> Vec<(String, String)> {
        let kept = self.lock();
        let its = |side: &Side| {
            let goal = kept.goals.get(&side.goal);
            side.agent == agent && goal.is_some_and(|goal| goal.repo_root == root)
        };
        let accepted = kept.clashes.iter().filter_map(|clash| {
            let [one, two] = &clash.sides;
            let (mine, other) = if its(one) { (one, two) } else { (two, one) };
            if !its(mine) || !kept.is_reviewed(mine) || !kept.is_accepted(other) {
                return None;
            }
            let work = kept.goals.get(&other.goal)?.team.work(&other.task)?;
            Some((work.code()?.base.clone(), other.tip.clone()))
        });
        accepted.collect()
    }

    /// The work of `side` is at `tip` now. When it changed, what was found
    /// about it says nothing any more.
    pub fn moved(&self, side: &Side, tip: &str) {
        if side.tip == tip {
            return;
        }
        self.lock()
            .clashes
            .retain(|clash| !clash.sides.contains(side));
        self.changes.tell();
    }
}

#[cfg(test)]
#[path = "team_goals_clash_tests.rs"]
mod tests;
