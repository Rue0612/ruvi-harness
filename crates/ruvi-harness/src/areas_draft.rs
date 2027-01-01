//! The teams of a project while the user changes them (harness decision
//! `0044`): plain data, with no screen and no daemon. The daemon checks each
//! change, so nothing here refuses a name or a path.

use std::collections::BTreeSet;
use std::mem;

use ruvi_harnessd::Partner;
use serde::Deserialize;
use serde_json::{Value, json};

/// How a team is named until the user does.
const UNNAMED: &str = "Team";

/// One team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Team {
    /// Names its card. Never given twice in a draft.
    pub card: u64,
    /// The daemon's id, once the user confirmed it.
    pub id: Option<String>,
    pub name: String,
    pub paths: Vec<String>,
    /// The number of its place on the map.
    pub place: u32,
    /// The other project, when the team works on two (decision `0153`).
    pub with: Option<Partner>,
}

/// A team as `team/areas` and `team/suggest_areas` say it.
#[derive(Clone, Debug, Deserialize)]
pub struct Told {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub place: Option<u32>,
    #[serde(default)]
    pub with: Option<Partner>,
}

/// The teams on the screen, the ones that count, and the way back.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub teams: Vec<Team>,
    /// Those that the user confirmed.
    confirmed: Vec<Team>,
    /// The teams before each change.
    before: Vec<Vec<Team>>,
    cards: u64,
}

impl Draft {
    /// A draft of the teams that count.
    pub fn new(confirmed: Vec<Told>) -> Self {
        let mut draft = Self::default();
        draft.fill(confirmed);
        draft.confirmed.clone_from(&draft.teams);
        draft
    }

    fn fill(&mut self, told: Vec<Told>) {
        self.teams.clear();
        for Told {
            id,
            name,
            paths,
            place,
            with,
        } in told
        {
            let card = self.add(name, paths);
            if let Some(team) = self.teams.iter_mut().find(|team| team.card == card) {
                team.id = id;
                team.place = place.unwrap_or(team.place);
                team.with = with;
            }
        }
    }

    /// Adds a team in the first free place and returns its card.
    fn add(&mut self, name: String, paths: Vec<String>) -> u64 {
        self.cards += 1;
        let taken: BTreeSet<u32> = self.teams.iter().map(|team| team.place).collect();
        let place = (1..=u32::MAX).find(|place| !taken.contains(place));
        self.teams.push(Team {
            card: self.cards,
            id: None,
            name,
            paths,
            place: place.unwrap_or(u32::MAX),
            with: None,
        });
        // The daemon gives the free places in this order, so a confirmed team
        // stays where it was.
        self.teams.sort_by_key(|team| team.place);
        self.cards
    }

    pub fn team(&self, card: u64) -> Option<&Team> {
        self.teams.iter().find(|team| team.card == card)
    }

    /// Keeps the teams as they are now, to come back to with [`Self::undo`].
    fn remember(&mut self) {
        self.before.push(self.teams.clone());
    }

    /// Makes `change` to the team of `card`, if it is there.
    fn change(&mut self, card: u64, change: impl FnOnce(&mut Team)) {
        if let Some(at) = self.teams.iter().position(|team| team.card == card) {
            self.remember();
            change(&mut self.teams[at]);
        }
    }

    pub fn rename(&mut self, card: u64, name: &str) {
        self.change(card, |team| name.trim().clone_into(&mut team.name));
    }

    /// Adds a folder or file to a team, out of the team that had it.
    pub fn add_path(&mut self, card: u64, path: &str) {
        let path = path.trim().trim_start_matches("./").trim_end_matches('/');
        if self.team(card).is_none() {
            return;
        }
        self.remember();
        for team in &mut self.teams {
            team.paths.retain(|has| has != path);
            if team.card == card {
                team.paths.push(path.to_owned());
            }
        }
    }

    /// Adds an empty team and returns its card.
    pub fn create(&mut self, name: &str) -> u64 {
        self.remember();
        self.add(name.trim().to_owned(), Vec::new())
    }

    /// Makes the team of `card` work with the project `with`, or only here.
    pub fn share(&mut self, card: u64, with: Option<Partner>) {
        self.change(card, |team| team.with = with);
    }

    /// Adds an empty team that works `with` another project, and returns its
    /// card.
    pub fn create_shared(&mut self, name: &str, with: Partner) -> u64 {
        let card = self.create(name);
        if let Some(team) = self.teams.iter_mut().find(|team| team.card == card) {
            team.with = Some(with);
        }
        card
    }

    pub fn remove(&mut self, card: u64) {
        self.remember();
        self.teams.retain(|team| team.card != card);
    }

    /// Puts the team of `card` into the one of `into`.
    pub fn join(&mut self, card: u64, into: u64) {
        let Some(gone) = self.team(card).filter(|_| card != into).cloned() else {
            return;
        };
        self.change(into, |team| {
            team.paths.extend(gone.paths);
            team.with = team.with.take().or(gone.with);
        });
        self.teams.retain(|team| team.card != card);
    }

    /// Takes `paths` out of the team of `card`, which are then in no team.
    pub fn take_out(&mut self, card: u64, paths: &BTreeSet<String>) {
        self.change(card, |team| team.paths.retain(|path| !paths.contains(path)));
    }

    /// Moves `paths` from the team of `card` to the one of `into`.
    pub fn send(&mut self, card: u64, paths: &BTreeSet<String>, into: u64) {
        if card == into || self.team(into).is_none() {
            return;
        }
        let mut sent = Vec::new();
        self.change(card, |team| {
            let all = mem::take(&mut team.paths);
            (sent, team.paths) = all.into_iter().partition(|path| paths.contains(path));
        });
        if let Some(team) = self.teams.iter_mut().find(|team| team.card == into) {
            team.paths.extend(sent);
        }
    }

    /// Makes a team of `paths` of the team of `card`, and returns its card.
    pub fn split(&mut self, card: u64, paths: &BTreeSet<String>) -> u64 {
        let names: BTreeSet<&str> = self.teams.iter().map(|team| team.name.as_str()).collect();
        let free = (1..).map(|number| format!("{UNNAMED} {number}"));
        let name = free.into_iter().find(|name| !names.contains(name.as_str()));
        self.take_out(card, paths);
        self.add(name.unwrap_or_default(), paths.iter().cloned().collect())
    }

    /// Shows `told` in the place of every team.
    pub fn replace(&mut self, told: Vec<Told>) {
        self.remember();
        self.fill(told);
    }

    /// Goes back to before the last change. `false` when there was none.
    pub fn undo(&mut self) -> bool {
        self.before.pop().map(|teams| self.teams = teams).is_some()
    }

    pub const fn can_undo(&self) -> bool {
        !self.before.is_empty()
    }

    /// Whether `team` still needs the user's yes.
    pub fn is_draft(&self, team: &Team) -> bool {
        !self.confirmed.contains(team)
    }

    /// Whether the teams that count are others.
    pub fn is_changed(&self) -> bool {
        self.teams != self.confirmed
    }

    /// How many teams count now.
    pub const fn confirmed(&self) -> usize {
        self.confirmed.len()
    }

    /// The user confirmed the teams, and the daemon answered `told`, in the
    /// same order: they are the ones that count now.
    pub fn confirm(&mut self, told: Vec<Told>) {
        for (team, told) in self.teams.iter_mut().zip(told) {
            team.id = told.id;
            team.place = told.place.unwrap_or(team.place);
        }
        self.confirmed.clone_from(&self.teams);
        self.before.clear();
    }

    /// The teams as `team/set_areas` takes them.
    pub fn wanted(&self) -> Value {
        let teams = self.teams.iter();
        teams
            .map(|team| {
                json!({
                    "id": team.id,
                    "name": team.name,
                    "paths": team.paths,
                    "with": team.with,
                })
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "areas_draft_tests.rs"]
mod tests;
