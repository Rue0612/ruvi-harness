//! What the end of the daemon means for goals (decision `0074`): which ones
//! keep it alive, what they keep for the next one, and how that one takes
//! them back (decision `0033`).

use std::io;

use super::{Goal, Goals, number};

/// Why a goal is paused when the daemon started again.
const STARTED_AGAIN: &str = "the harness started again";

impl Goal {
    /// Keeps what the agent of `task` hears next, until its turn starts.
    pub fn hold(&mut self, task: &str, prompt: &str) {
        self.held.insert(task.to_owned(), prompt.to_owned());
    }

    /// The turn on what was held starts.
    pub fn give_held(&mut self, task: &str) {
        self.held.remove(task);
    }

    /// What the agent of `task` was to hear next.
    #[must_use]
    pub fn held(&self, task: &str) -> Option<&str> {
        self.held.get(task).map(String::as_str)
    }
}

impl Goals {
    /// Takes the areas and the goals back from their files, once, before any is added.
    /// Those that would go on by themselves are paused, unless they `go_on`:
    /// the user may not be there, and agents cost tokens. Returns their ids.
    ///
    /// # Errors
    ///
    /// When the files can't be read. One that is damaged only stays out.
    pub fn load(&self, go_on: bool) -> io::Result<Vec<String>> {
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
                    if !go_on && goal.is_moving() {
                        goal.team.pause(STARTED_AGAIN);
                    }
                    kept.goals.insert(id, goal);
                }
                Err(err) => eprintln!("ruvi-harnessd: the team of `{id}` is not read: {err}"),
            }
        }
        Ok(kept.goals.keys().cloned().collect())
    }

    /// Nothing changes any more: what the end of the daemon cuts must not
    /// count as something that an agent did.
    pub fn freeze(&self) {
        let mut kept = self.lock();
        kept.frozen = true;
        for goal in kept.goals.values() {
            goal.tests.stop();
        }
    }

    /// Counts tokens spent on `task` of goal `id`, also at the very end.
    pub fn spent(&self, id: &str, task: &str, tokens: u64) {
        if let Some(goal) = self.lock().goals.get_mut(id) {
            goal.spent(task, tokens);
            self.save(id, goal);
        }
        self.changes.tell();
    }

    /// How many are not over, with the plans that wait for the user.
    #[must_use]
    pub fn open(&self) -> usize {
        let kept = self.lock();
        let goals = kept.goals.values().filter(|goal| !goal.is_over());
        goals.count() + kept.drafts.len()
    }

    /// Whether one goes on without the user. A new agent needs a `free`
    /// place.
    #[must_use]
    pub fn can_go_on(&self, free: bool) -> bool {
        let kept = self.lock();
        kept.goals.iter().any(|(id, goal)| {
            let team = &goal.team;
            let runs = !goal.is_over() && team.paused().is_none();
            let opens = || {
                let ready = kept.ready(id).is_some_and(|ready| !ready.is_empty());
                free && (ready || !team.going_back().is_empty())
            };
            let mut working = goal.working().into_iter();
            let works = working.any(|(task, _)| !team.is_held(&task));
            runs && (works || team.to_test_together().is_some() || opens())
        })
    }
}

#[cfg(test)]
#[path = "team_goals_end_tests.rs"]
mod tests;
