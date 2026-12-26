//! How many agents a plan is worth. One agent is the default: a team spends
//! more, so it has to save time.

use std::collections::BTreeMap;

use super::{Piece, Plan, Size};

/// A team has to be this much faster than one agent, in percent of the work
/// that one agent would do in the same time. A first guess, to adjust after
/// the benchmark (§9).
pub const MIN_SPEEDUP_PERCENT: u32 = 150;
/// Most pieces at the same time for one team.
pub const MAX_ONE_TEAM: usize = 4;

/// What fits a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeamSize {
    /// One agent does it all.
    OneAgent,
    /// One team.
    OneTeam,
    /// More pieces at once than one team handles.
    SeveralTeams,
}

/// What can run at the same time in a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    /// Most pieces that run at the same time, with no limit of agents.
    pub at_once: usize,
    /// How much faster than one agent the pieces go, at best, in percent.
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
        let all: u32 = self.pieces.iter().map(|piece| piece.size.work()).sum();
        let longest = spans.iter().map(|(_, end)| *end).max().unwrap_or(0);
        let running = |at: u32| spans.iter().filter(|(s, e)| (*s..*e).contains(&at)).count();
        let at_once = spans.iter().map(|(start, _)| running(*start)).max();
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

    /// When each piece starts and ends if each starts as soon as it can. A
    /// piece waits only for those in `after`: it starts from the signatures
    /// of what it needs.
    fn spans(&self) -> Vec<(u32, u32)> {
        let mut ends: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
        // Each round places at least one piece, unless they go in a circle.
        for _ in &self.pieces {
            for piece in &self.pieces {
                if let Some(start) = start(piece, &ends) {
                    ends.insert(&piece.id, (start, start + piece.size.work()));
                }
            }
        }
        ends.into_values().collect()
    }
}

/// When the last piece that `piece` waits for ends, once all are placed.
fn start(piece: &Piece, ends: &BTreeMap<&str, (u32, u32)>) -> Option<u32> {
    piece.after.iter().try_fold(0, |start, id| {
        let (_, end) = ends.get(id.as_str())?;
        Some(start.max(*end))
    })
}
