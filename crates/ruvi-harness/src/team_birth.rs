//! Where a new card of a project's map is born (harness decision `0050`): the
//! free place that leaves the most goals with their lines, then the shortest
//! lines. It judges a place on a coarse copy of Ruvi's map, where a line goes
//! through the gaps and round the outside, and never crosses another goal's.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::path::PathBuf;

use crate::team_list::{Area, Goal, uses};
use crate::team_places::{Slot, slot};

/// A goal's card, and the cards of its teams.
pub type Line = (Slot, Vec<Slot>);

/// The numbers a card can be born with: up to four rows each way.
pub const PLACES: u32 = 20;
/// Cells of a card, each way.
const CARD: i32 = 3;
/// Cells between two columns, two rows, and outside the outer cards.
const GAP: (i32, i32, i32) = (4, 2, 4);
/// What one step, a step on the goal's own line, and a turn cost.
const STEP: u32 = 3;
const OWN_STEP: u32 = 1;
const TURN: u32 = 8;
/// What each row past the ones next to the middle costs, times itself.
const FAR_ROW: u32 = 6;
/// Up, right, down and left.
const WAYS: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

/// The places picked for new cards of a project's map, by their numbers,
/// for the daemon to keep.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Born {
    pub root: PathBuf,
    /// By the team's id.
    pub teams: BTreeMap<String, u32>,
    /// By the goal's id.
    pub goals: BTreeMap<String, u32>,
}

/// Picks a place for each card of a project's map that has none chosen: the
/// teams with a goal in `goals`, then the goals that map shows. `held` is
/// where this Ruvi already shows one, which stays. An idle team that was
/// never chosen holds no place.
pub fn born(
    root: PathBuf,
    areas: &[&Area],
    goals: &[&Goal],
    held: impl Fn(&Area) -> Option<Slot>,
    held_goal: impl Fn(&Goal) -> Option<Slot>,
) -> Born {
    let mut born = Born {
        root,
        teams: BTreeMap::new(),
        goals: BTreeMap::new(),
    };
    let here: Vec<&Goal> = goals
        .iter()
        .copied()
        .filter(|g| g.areas.len() != 1)
        .collect();
    let mut new_teams: Vec<&Area> = areas
        .iter()
        .copied()
        .filter(|a| !a.chosen && goals.iter().any(|g| uses(g, &a.id)))
        .collect();
    let mut new_goals: Vec<&Goal> = here.iter().copied().filter(|g| !g.chosen).collect();
    new_teams.sort_by_key(|area| area.place);
    new_goals.sort_by_key(|goal| goal.place);

    // What stays where it is: chosen places first, then what this Ruvi shows.
    let mut map = Known::default();
    for area in areas.iter().filter(|a| a.chosen) {
        map.team(&area.id, slot(area.place));
    }
    for goal in here.iter().filter(|g| g.chosen) {
        goal.place
            .map(slot)
            .into_iter()
            .for_each(|at| map.goal(goal, at));
    }
    new_teams.retain(|area| {
        let Some(at) = held(area).filter(|at| map.is_free(*at)) else {
            return true;
        };
        map.team(&area.id, at);
        born.teams.extend(number(at).map(|n| (area.id.clone(), n)));
        false
    });
    new_goals.retain(|goal| {
        let Some(at) = held_goal(goal).filter(|at| map.is_free(*at)) else {
            return true;
        };
        map.goal(goal, at);
        born.goals.extend(number(at).map(|n| (goal.id.clone(), n)));
        false
    });

    for area in new_teams {
        if let Some(at) = pick(&map.cards, &map.lines(), &[]) {
            map.team(&area.id, at);
            born.teams.extend(number(at).map(|n| (area.id.clone(), n)));
        }
    }
    for goal in new_goals {
        if let Some(at) = pick(&map.cards, &map.lines(), &map.teams_of(goal)) {
            map.goal(goal, at);
            born.goals.extend(number(at).map(|n| (goal.id.clone(), n)));
        }
    }
    born
}

/// The cards that have their place.
#[derive(Default)]
struct Known<'a> {
    cards: Vec<Slot>,
    teams: BTreeMap<&'a str, Slot>,
    goals: Vec<(&'a Goal, Slot)>,
}

impl<'a> Known<'a> {
    fn is_free(&self, at: Slot) -> bool {
        !self.cards.contains(&at)
    }

    fn team(&mut self, id: &'a str, at: Slot) {
        self.cards.push(at);
        self.teams.insert(id, at);
    }

    fn goal(&mut self, goal: &'a Goal, at: Slot) {
        self.cards.push(at);
        self.goals.push((goal, at));
    }

    fn teams_of(&self, goal: &Goal) -> Vec<Slot> {
        let of = goal.areas.iter();
        of.filter_map(|used| self.teams.get(used.id.as_str()).copied())
            .collect()
    }

    fn lines(&self) -> Vec<Line> {
        let goals = self.goals.iter();
        goals.map(|(goal, at)| (*at, self.teams_of(goal))).collect()
    }
}

/// The number that stands for the place `at`.
fn number(at: Slot) -> Option<u32> {
    (1..=PLACES).find(|&n| slot(n) == at)
}

/// The free place where a card of a goal of the teams at `teams` hides the
/// fewest lines. `cards` are those there are, and `lines` their goals. A card
/// with no teams takes the nearest place that hides none.
pub fn pick(cards: &[Slot], lines: &[Line], teams: &[Slot]) -> Option<Slot> {
    let free = (1..=PLACES).map(slot).filter(|at| !cards.contains(at));
    free.min_by_key(|&at| {
        let mut cards = cards.to_vec();
        cards.push(at);
        let mut lines = lines.to_vec();
        if !teams.is_empty() {
            lines.push((at, teams.to_vec()));
        }
        let (lost, length) = judge(&cards, &lines);
        let rows = u32::from(at.1.unsigned_abs());
        let away = u32::from(at.0.unsigned_abs()) + rows;
        (
            lost,
            length + FAR_ROW * rows.saturating_sub(1).pow(2) + away,
        )
    })
}

/// How many goals of `lines` can't have all their lines among `cards`, and
/// how long the others' are. The shortest goals draw first.
pub fn judge(cards: &[Slot], lines: &[Line]) -> (usize, u32) {
    let mut grid = Grid::new(cards);
    let mut order: Vec<_> = lines.iter().enumerate().collect();
    order.sort_by_key(|(_, (at, teams))| {
        let far = |team: &Slot| at.0.abs_diff(team.0) + at.1.abs_diff(team.1);
        teams.iter().map(far).sum::<u16>()
    });
    let (mut lost, mut length) = (0, 0);
    for (goal, (at, teams)) in order {
        let mut drawn = Vec::new();
        let all = teams.iter().all(|team| {
            let Some((cost, cells)) = grid.route(*at, *team, goal + 1) else {
                return false;
            };
            length += cost;
            for cell in cells {
                if grid.owner[cell] == 0 {
                    grid.owner[cell] = goal + 1;
                    drawn.push(cell);
                }
            }
            true
        });
        if !all {
            lost += 1;
            for cell in drawn {
                grid.owner[cell] = 0;
            }
        }
    }
    (lost, length)
}

/// The cells of a map.
struct Grid {
    width: i32,
    height: i32,
    /// The column and row at the top left.
    first: (i32, i32),
    card: Vec<bool>,
    /// The goal whose line has each cell, or `0`.
    owner: Vec<usize>,
}

impl Grid {
    fn new(cards: &[Slot]) -> Self {
        let ends = |of: fn(&Slot) -> i16| {
            let all = cards.iter().map(of).chain([0]);
            let (low, high) = all.fold((0, 0), |(low, high), n| (low.min(n), high.max(n)));
            (i32::from(low), i32::from(high))
        };
        let (columns, rows) = (ends(|at| at.0), ends(|at| at.1));
        let size = |(low, high): (i32, i32), gap| (high - low) * (CARD + gap) + CARD + 2 * GAP.2;
        let (width, height) = (size(columns, GAP.0), size(rows, GAP.1));
        let cells = usize::try_from(width * height).unwrap_or(0);
        let mut grid = Self {
            width,
            height,
            first: (columns.0, rows.0),
            card: vec![false; cells],
            owner: vec![0; cells],
        };
        for &at in cards.iter().chain([&(0, 0)]) {
            let (x, y) = grid.corner(at);
            for (dx, dy) in (0..CARD).flat_map(|dx| (0..CARD).map(move |dy| (dx, dy))) {
                if let Some(cell) = grid.cell(x + dx, y + dy) {
                    grid.card[cell] = true;
                }
            }
        }
        grid
    }

    fn corner(&self, (column, row): Slot) -> (i32, i32) {
        (
            GAP.2 + (i32::from(column) - self.first.0) * (CARD + GAP.0),
            GAP.2 + (i32::from(row) - self.first.1) * (CARD + GAP.1),
        )
    }

    fn cell(&self, x: i32, y: i32) -> Option<usize> {
        let inside = (0..self.width).contains(&x) && (0..self.height).contains(&y);
        usize::try_from(y * self.width + x).ok().filter(|_| inside)
    }

    /// The cell beside each side of a card, with the way out of that side.
    fn doors(&self, at: Slot) -> [(i32, i32, usize); 4] {
        let (x, y) = self.corner(at);
        [
            (x + 1, y - 1, 0),
            (x + CARD, y + 1, 1),
            (x + 1, y + CARD, 2),
            (x - 1, y + 1, 3),
        ]
    }

    /// The cheapest line of `goal` from the card at `from` to that at `to`:
    /// its cost and cells.
    fn route(&self, from: Slot, to: Slot, goal: usize) -> Option<(u32, Vec<usize>)> {
        let free = |cell: usize| !self.card[cell] && [0, goal].contains(&self.owner[cell]);
        // A state is a cell and the way the line goes in it.
        let mut cost = vec![u32::MAX; self.card.len() * WAYS.len()];
        let mut before = vec![usize::MAX; cost.len()];
        let mut next = BinaryHeap::new();
        for (x, y, way) in self.doors(from) {
            if let Some(cell) = self.cell(x, y).filter(|&cell| free(cell)) {
                cost[cell * 4 + way] = 0;
                next.push(Reverse((0, cell * 4 + way)));
            }
        }
        let ends = self.doors(to).map(|(x, y, way)| {
            let cell = self.cell(x, y);
            cell.map(|cell| cell * 4 + (way + 2) % 4)
        });
        while let Some(Reverse((so_far, state))) = next.pop() {
            if cost[state] < so_far {
                continue;
            }
            if ends.contains(&Some(state)) {
                let back = std::iter::successors(Some(state), |&s| {
                    Some(before[s]).filter(|&s| s != usize::MAX)
                });
                return Some((so_far, back.map(|s| s / 4).collect()));
            }
            let (cell, way) = (i32::try_from(state / 4).ok()?, state % 4);
            let (x, y) = (cell % self.width, cell / self.width);
            for (turn, (dx, dy)) in WAYS.iter().enumerate() {
                let Some(to) = self.cell(x + dx, y + dy).filter(|&to| free(to)) else {
                    continue;
                };
                if turn == (way + 2) % 4 {
                    continue;
                }
                let step = if self.owner[to] == goal {
                    OWN_STEP
                } else {
                    STEP
                };
                let now = so_far + step + if turn == way { 0 } else { TURN };
                let state_to = to * 4 + turn;
                if now < cost[state_to] {
                    cost[state_to] = now;
                    before[state_to] = state;
                    next.push(Reverse((now, state_to)));
                }
            }
        }
        None
    }
}

#[cfg(test)]
#[path = "team_birth_tests.rs"]
mod tests;
