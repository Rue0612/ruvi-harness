//! Which goal's task has its turn on code that several goals want
//! (`docs/collective-design.md` §5, decision `0040`). Tasks of one plan
//! that own the same code name each other in `after`, so this is only between
//! plans.

use super::work::Stage;
use super::{TaskState, Team};
use crate::plan::Task;

impl Team {
    /// Whether some task here goes before `task`, of another goal, on code
    /// that both own. `came_first` says that this goal is the older one, so
    /// its tasks that could start now go first too.
    #[must_use]
    pub fn goes_before(&self, task: &Task, came_first: bool) -> bool {
        let has_turn = |id: &str| match self.work.get(id).map(|work| &work.stage) {
            // The user has not accepted its work, and nobody else can see it.
            Some(
                Stage::Working { .. }
                | Stage::Joining { .. }
                | Stage::Back { .. }
                | Stage::Review { .. },
            ) => true,
            Some(Stage::Open) => came_first && self.state(id) == Some(TaskState::Next),
            Some(Stage::Stuck | Stage::Done | Stage::LeftOut) | None => false,
        };
        self.plan
            .tasks
            .iter()
            .any(|mine| has_turn(&mine.id) && share_code(mine, task))
    }
}

fn share_code(one: &Task, other: &Task) -> bool {
    let in_other = |item: &_| other.owns.iter().any(|theirs| theirs.overlaps(item));
    one.owns.iter().any(in_other)
}
