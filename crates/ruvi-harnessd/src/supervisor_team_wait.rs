//! An agent of a team waits here between its turns: while its team is paused
//! (decision `0032`) and while the daemon makes place for another one
//! (decision `0074`).

use std::path::PathBuf;

use crate::lifetime::Busy;
use crate::supervisor::Supervisor;
use crate::supervisor_team_run::LONGEST_WAIT;

/// An agent at work on a task.
#[derive(Clone)]
pub(crate) struct Post {
    pub goal: String,
    pub task: String,
    pub agent: String,
    pub root: PathBuf,
}

impl Supervisor {
    /// Waits until the team is not paused and the daemon takes turns, and
    /// keeps the daemon with `busy` only outside that wait. `false` when the
    /// goal is over, the agent has no task any more or the daemon ends.
    pub(crate) fn wait_while_paused(&self, post: &Post, busy: &mut Option<Busy>) -> bool {
        // Its next turn finds out that it was stopped.
        let gone = |post: &Post| self.agents.get(&post.root, &post.agent).is_none();
        loop {
            match self.is_paused(post) {
                None => return false,
                Some(paused) => {
                    let may = !paused || gone(post);
                    if may && busy.is_some() && self.life.takes_turns() {
                        return true;
                    }
                }
            }
            *busy = None;
            if !self.wait_to_go_on(post, gone) {
                return false;
            }
            *busy = self.life.wait_for_turn();
            if busy.is_none() {
                return false;
            }
        }
    }

    /// Waits until the team is not paused, or `enough`. `false` when the goal
    /// is over or the agent has no task any more.
    pub(crate) fn wait_to_go_on(&self, post: &Post, enough: impl Fn(&Post) -> bool) -> bool {
        loop {
            let seen = self.agents.changes().count();
            match self.is_paused(post) {
                Some(paused) if !paused || enough(post) => return true,
                Some(_) => self.agents.changes().wait(seen, LONGEST_WAIT),
                None => return false,
            }
        }
    }

    /// Whether the team is paused, or `None` when the agent has not the task
    /// any more.
    fn is_paused(&self, post: &Post) -> Option<bool> {
        let state = self.goals.look(&post.goal, |goal| {
            let its = goal.team.work(&post.task)?.agent()?;
            (its == post.agent).then(|| goal.team.is_held(&post.task))
        });
        state.flatten()
    }
}
