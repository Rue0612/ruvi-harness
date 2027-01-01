//! The projects of the other Ruvis on the map (harness decision `0144`): each
//! is a folder beside this Ruvi's own, with the teams, goals and agents that
//! its Ruvi tells of (decision `0143`). Here they only show: what one does with
//! them happens there.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use super::{Drawing, NO_GOAL, goal_id, project_id, project_map, team_id, team_map};
use crate::agents_map_cards::{DEFAULT, span};
use crate::agents_map_cards::{MUTED, OPEN, State, WHERE, card_id, doing_now, project_name};
use crate::other_ruvis_join::Elsewhere;
use crate::other_ruvis_said::{Agent, Goal, GoalIs, Team, There, Waits};
use crate::team_map_cards::{
    Card, HEADING, Holds, OPEN_FOLDER, Pace, Spot, action, labelled, project_card, team_folder,
};

/// Something with a card of its own there: an agent, or what waits for the
/// user without one that runs.
struct Piece<'a> {
    agent: Option<&'a Agent>,
    /// What it needs from the user, in the words of the pending list.
    asks: Option<&'a Waits>,
    goal: Option<&'a str>,
    /// Its team. Without one it is in the project, or under its goal there.
    team: Option<&'a str>,
}

impl Piece<'_> {
    fn state(&self) -> State {
        match self.agent {
            // Its service may call an agent idle whose work waits in a chat.
            Some(agent) if self.asks.is_none() => agent.state,
            _ => State::Waiting,
        }
    }

    fn waits(&self) -> bool {
        self.state() == State::Waiting
    }

    /// The name of its agent, also of one that ended.
    fn who(&self) -> Option<&str> {
        let ended = self.asks.and_then(|asks| asks.agent.as_deref());
        self.agent.map(|agent| agent.id.as_str()).or(ended)
    }

    fn id(&self, root: &Path) -> String {
        match (self.who(), self.asks) {
            // Such an id is one plain name, so no two are the same path.
            (Some(id), _) => card_id("e", &root.join(id)),
            (None, Some(asks)) => {
                let goal = asks.goal.as_deref().unwrap_or_default();
                let what = [asks.kind.name(), goal, &asks.place, &asks.text];
                // No text has a line break.
                card_id("u", &root.join(what.join("\n")))
            }
            (None, None) => card_id("u", root),
        }
    }

    /// Under a goal the name of the agent comes first, as in its own Ruvi.
    fn card(&self) -> Card {
        let state = self.state();
        let asks = self.asks.map(|asks| asks.text.as_str());
        let (title, label, lines) = if let Some(agent) = self.agent {
            let now = doing_now(state, asks.or(agent.now.as_deref()), agent.task.is_some());
            match agent.task.as_deref() {
                Some(task) if self.goal.is_some() => {
                    let task = labelled("Task: ", task, DEFAULT);
                    (&*agent.id, "AGENT", vec![task, vec![now]])
                }
                Some(task) => (task, "", vec![vec![span(&agent.id, MUTED)], vec![now]]),
                None => (&*agent.id, "AGENT", vec![vec![now]]),
            }
        } else {
            let who = self.who().map(|who| vec![span(who, MUTED)]);
            (asks.unwrap_or_default(), "", who.into_iter().collect())
        };
        Card {
            title: title.to_owned(),
            label,
            border: "none",
            style: state.style(),
            status: Some(span(state.name(), state.style())),
            waits: self.waits(),
            lines,
            actions: vec![where_it_is()],
        }
    }
}

/// What `<CR>` does on a card there.
fn where_it_is() -> Value {
    action(OPEN, WHERE, "")
}

/// Whether `waits` is the plan of a goal, whose line says so.
fn is_drafts(waits: &Waits, there: &There) -> bool {
    let of = |goal: &Goal| waits.goal.as_ref() == Some(&goal.id) && goal.state == GoalIs::Draft;
    there.goals.iter().any(of)
}

fn pieces(there: &There) -> Vec<Piece<'_>> {
    // One that names no team of its goal is with the goal's first one.
    let team_of = |goal: Option<&str>, team: Option<&str>| {
        let goal = there.goals.iter().find(|one| Some(&*one.id) == goal)?;
        let mut teams = goal.teams.iter().map(String::as_str);
        teams.clone().find(|id| Some(*id) == team).or(teams.next())
    };
    let agents = there.agents.iter().map(|agent| Piece {
        agent: Some(agent),
        asks: (there.pending.iter()).find(|one| one.agent.as_ref() == Some(&agent.id)),
        goal: agent.goal.as_deref(),
        team: team_of(agent.goal.as_deref(), agent.team.as_deref()),
    });
    let mut known: HashSet<&str> = there.agents.iter().map(|agent| &*agent.id).collect();
    let left = there.pending.iter().filter(|one| !is_drafts(one, there));
    let left = left.filter(|one| one.agent.as_deref().is_none_or(|id| known.insert(id)));
    let left = left.map(|one| Piece {
        agent: None,
        asks: Some(one),
        goal: one.goal.as_deref(),
        team: team_of(one.goal.as_deref(), None),
    });
    agents.chain(left).collect()
}

/// One project of another Ruvi, ready to draw.
struct Far<'a> {
    root: &'a Path,
    there: &'a There,
    pieces: Vec<Piece<'a>>,
}

impl<'a> Far<'a> {
    fn needs(&self, goal: &Goal) -> usize {
        match goal.state {
            GoalIs::Draft => 1,
            _ => self.of(goal).filter(|piece| piece.waits()).count(),
        }
    }

    fn of(&self, goal: &Goal) -> impl Iterator<Item = &Piece<'a>> {
        let id = goal.id.clone();
        let pieces = self.pieces.iter();
        pieces.filter(move |piece| piece.goal == Some(&*id))
    }

    /// The goals of `team`, or those of none.
    fn goals(&self, team: Option<&str>) -> Vec<&'a Goal> {
        let is_in = |goal: &&Goal| match team {
            Some(id) => goal.teams.iter().any(|one| one == id),
            None => goal.teams.is_empty(),
        };
        self.there.goals.iter().filter(is_in).collect()
    }

    /// The teams with something to do.
    fn busy(&self) -> impl Iterator<Item = &'a Team> {
        let teams = self.there.teams.iter();
        teams.filter(|team| !self.goals(Some(&team.id)).is_empty())
    }

    fn folder(&self) -> Card {
        let drafts = self.there.goals.iter();
        let drafts = drafts.filter(|goal| goal.state == GoalIs::Draft).count();
        let waiting = self.pieces.iter().filter(|piece| piece.waits()).count();
        let mut agents = self.there.agents.iter();
        let holds = Holds {
            teams: self.busy().count(),
            agents: agents.len(),
            needs: drafts + waiting,
            at_work: agents.any(|agent| agent.state == State::Working),
        };
        project_card(&project_name(self.root), holds)
    }

    fn team(&self, team: &Team) -> Card {
        let goals = self.goals(Some(&team.id));
        let here = self.pieces.iter();
        let here = here.filter(|piece| piece.team == Some(&*team.id));
        let working = here.filter(|piece| piece.state() == State::Working);
        let needs = goals.iter().map(|goal| self.needs(goal)).sum();
        team_folder(&team.name, [goals.len(), 0], working.count(), needs)
    }

    /// The line of `goal` in the folder of `team`.
    fn goal(&self, goal: &Goal, team: Option<&str>) -> Card {
        let others = self.there.teams.iter().filter(|other| {
            team.is_some_and(|team| team != other.id) && goal.teams.contains(&other.id)
        });
        let also: Vec<&str> = others.map(|team| team.name.as_str()).collect();
        let pace = Pace {
            state: goal.state.into(),
            done: goal.done,
            next: goal.next,
            total: goal.total,
            needs: self.needs(goal),
        };
        let is_draft = goal.state == GoalIs::Draft;
        Card {
            title: goal.name.clone(),
            label: "GOAL",
            border: HEADING,
            style: pace.style(),
            status: pace.words(None),
            waits: false,
            lines: vec![vec![pace.bar(&also)]],
            actions: is_draft.then(where_it_is).into_iter().collect(),
        }
    }
}

impl Drawing<'_> {
    /// The folder of the project at `root`, closed while the user is in
    /// another.
    pub(super) fn far_folder(&mut self, root: &Path, there: &There) {
        let pieces = pieces(there);
        let far = Far {
            root,
            there,
            pieces,
        };
        let map = project_map(root);
        let on = Spot {
            map: Some(&map),
            ..Spot::default()
        };
        let mut folder = far.folder();
        folder.border = OPEN_FOLDER;
        let id = project_id(root);
        if self.put(&id, on, folder, None) {
            self.map.elsewhere.insert(root.to_owned(), id);
        }
    }

    /// What is in that folder.
    pub(super) fn far_project(&mut self, root: &Path, there: &There) {
        let pieces = pieces(there);
        let far = Far {
            root,
            there,
            pieces,
        };
        let map = project_map(root);
        for team in far.busy() {
            let opens = team_map(root, &team.id);
            let spot = Spot {
                map: Some(&map),
                opens: Some(&opens),
                ..Spot::default()
            };
            self.put(&team_id(root, &team.id), spot, far.team(team), None);
        }
        self.far_inside(&far, &map, None);
        for team in far.busy() {
            let map = team_map(root, &team.id);
            let on = Spot {
                map: Some(&map),
                ..Spot::default()
            };
            let mut folder = far.team(team);
            folder.border = OPEN_FOLDER;
            folder.status = None;
            self.put(&map, on, folder, None);
            self.far_inside(&far, &map, Some(&team.id));
        }
    }

    /// What stands in the folder of `team`, or in the project's: its goals
    /// over their agents, what is of no goal, and the plans at the end.
    fn far_inside(&mut self, far: &Far<'_>, map: &str, team: Option<&str>) {
        let (drafts, goals): (Vec<_>, Vec<_>) = far
            .goals(team)
            .into_iter()
            .partition(|goal| goal.state == GoalIs::Draft);
        for goal in &goals {
            self.far_goal(far, goal, map, team);
        }
        let loose = far.pieces.iter().filter(|piece| piece.goal.is_none());
        let loose: Vec<_> = loose.filter(|_| team.is_none()).collect();
        let line = !goals.is_empty() && !loose.is_empty();
        let line = line.then(|| self.line("n", NO_GOAL, Some(map))).flatten();
        for piece in loose {
            self.far_piece(far.root, piece, map, line.as_deref());
        }
        for goal in drafts {
            self.far_goal(far, goal, map, team);
        }
    }

    fn far_goal(&mut self, far: &Far<'_>, goal: &Goal, map: &str, team: Option<&str>) {
        let id = goal_id(Some(map), &goal.id);
        let on = Spot {
            map: Some(map),
            ..Spot::default()
        };
        let is_draft = goal.state == GoalIs::Draft;
        let mut card = far.goal(goal, team);
        // Ruvi counts the cards that wait, and a goal of two teams has two.
        card.waits = is_draft && goal.teams.first().map(String::as_str) == team;
        if !self.put(&id, on, card, None) {
            return;
        }
        if is_draft {
            let there = Elsewhere::new(far.root, None, true);
            self.map.there.insert(id.clone(), there);
        }
        for piece in far.of(goal).filter(|piece| piece.team == team) {
            self.far_piece(far.root, piece, map, Some(&id));
        }
    }

    fn far_piece(&mut self, root: &Path, piece: &Piece<'_>, map: &str, under: Option<&str>) {
        let id = piece.id(root);
        let spot = Spot {
            map: Some(map),
            under,
            ..Spot::default()
        };
        if self.put(&id, spot, piece.card(), None) {
            let there = Elsewhere::new(root, piece.who(), piece.waits());
            self.map.there.insert(id, there);
        }
    }
}

#[cfg(test)]
#[path = "team_map_elsewhere_tests.rs"]
mod tests;
