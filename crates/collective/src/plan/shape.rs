//! How many agents a plan is worth. One agent is the default: a team spends
//! more, so it has to save time.

use std::collections::BTreeMap;

use super::{Plan, Size, Task};

/// A team has to be this much faster than one agent, in percent of the work
/// that one agent would do in the same time. A first guess, to adjust after
/// the benchmark (§9).
pub const MIN_SPEEDUP_PERCENT: u32 = 150;
/// Most tasks at the same time for one team.
pub const MAX_ONE_TEAM: usize = 4;

/// What fits a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeamSize {
    /// One agent does it all.
    OneAgent,
    /// One team.
    OneTeam,
    /// More tasks at once than one team handles.
    SeveralTeams,
}

/// What can run at the same time in a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    /// Most tasks that run at the same time, with no limit of agents.
    pub at_once: usize,
    /// How much faster than one agent the tasks go, at best, in percent.
    pub speedup_percent: u32,
    /// What fits it.
    pub fits: TeamSize,
}

impl Size {
    /// How much work it is, next to the other sizes.
    const fn work(self) -> u32 {
        match self {
            Self::Small => 1,
            Self::Medium => 2,
            Self::Large => 4,
        }
    }
}

impl Plan {
    /// What can run at the same time. The plan must have passed
    /// [`check`](Self::check).
    #[must_use]
    pub fn shape(&self) -> Shape {
        let spans = self.spans();
        let all: u32 = self.tasks.iter().map(|task| task.size.work()).sum();
        let longest = spans.values().map(|(_, end)| *end).max().unwrap_or(0);
        let running = |at: u32| {
            spans
                .values()
                .filter(|(s, e)| (*s..*e).contains(&at))
                .count()
        };
        let at_once = spans.values().map(|(start, _)| running(*start)).max();
        let at_once = at_once.unwrap_or(0);
        let speedup_percent = (all * 100).checked_div(longest).unwrap_or(100);
        let fits = if speedup_percent < MIN_SPEEDUP_PERCENT {
            TeamSize::OneAgent
        } else if at_once > MAX_ONE_TEAM {
            TeamSize::SeveralTeams
        } else {
            TeamSize::OneTeam
        };
        Shape {
            at_once,
            speedup_percent,
            fits,
        }
    }

    /// When each task starts and ends if each starts as soon as it can, in
    /// units of the smallest size. A task waits only for those in `after`: it
    /// starts from the signatures of what it needs.
    #[must_use]
    pub fn spans(&self) -> BTreeMap<&str, (u32, u32)> {
        let mut ends: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
        // Each round places at least one task, unless they go in a circle.
        for _ in &self.tasks {
            for task in &self.tasks {
                if let Some(start) = start(task, &ends) {
                    ends.insert(&task.id, (start, start + task.size.work()));
                }
            }
        }
        ends
    }
}

/// When the last task that `task` waits for ends, once all are placed.
fn start(task: &Task, ends: &BTreeMap<&str, (u32, u32)>) -> Option<u32> {
    task.after.iter().try_fold(0, |start, id| {
        let (_, end) = ends.get(id.as_str())?;
        Some(start.max(*end))
    })
}
