//! Which goal's task has its turn on code that several goals want
//! (`docs/collective-design.md` §5, decision `0040`). Tasks of one plan never
//! own the same code, so this is only between plans.

use super::{TaskState, Team};
use crate::plan::Task;

impl Team {
    /// Whether some task here goes before `task`, of another goal, on code
    /// that both own. `came_first` says that this goal is the older one, so
    /// its tasks that could start now go first too.
    #[must_use]
    pub fn goes_before(&self, task: &Task, came_first: bool) -> bool {
        let has_turn = |state| match state {
            // The user has not accepted its work, and nobody else can see it.
            TaskState::Working | TaskState::NeedsReview => true,
            TaskState::Next => came_first,
            TaskState::Waiting | TaskState::Paused | TaskState::Stuck | TaskState::Done => false,
        };
        self.plan
            .tasks
            .iter()
            .any(|mine| self.state(&mine.id).is_some_and(has_turn) && share_code(mine, task))
    }
}

fn share_code(one: &Task, other: &Task) -> bool {
    let in_other = |item: &_| other.owns.iter().any(|theirs| theirs.overlaps(item));
    one.owns.iter().any(in_other)
}
