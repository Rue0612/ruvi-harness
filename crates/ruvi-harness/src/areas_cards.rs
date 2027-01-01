//! What the screen of a project's teams shows (harness decision `0044`): the
//! project in the middle and a card for each team around it.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::TeamKeys;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::{
    DEFAULT, INFO, MAX_MENU_TEXT, MAX_TEXT, MUTED, WARN, card_key, count, span,
};
use crate::areas_draft::{Draft, Team};
use crate::areas_share::{Offer, name_in};
use crate::areas_state::Goals;
use crate::team_map_cards::FOLDER;
use crate::team_places::slot;

/// The card of the project.
pub const PROJECT: &str = "project";
/// How the card of a team starts.
const TEAM: &str = "team-";

/// What the cards send.
pub const OPEN: &str = "open";
pub const RENAME: &str = "rename";
pub const JOIN: &str = "join";
pub const WITH: &str = "with";
pub const ADD: &str = "add";
pub const REMOVE: &str = "remove";
pub const NEW: &str = "new";
pub const UNDO: &str = "undo";
pub const SUGGEST: &str = "suggest";
pub const ACCEPT: &str = "accept";
pub const PICK: &str = "pick";
pub const CANCEL: &str = "cancel";

/// Longest path on a card, which cuts the start of a longer one.
const PATH_CHARS: usize = 22;

/// How many files each team has, as `team/count_files` answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Counts {
    /// For each team, those of each of its paths.
    pub areas: Vec<Vec<usize>>,
    /// Files in no team.
    pub none: usize,
}

impl Counts {
    /// The paths of `draft.teams[at]` with their files, the largest first.
    pub fn paths<'a>(&self, draft: &'a Draft, at: usize) -> Vec<(&'a str, Option<usize>)> {
        let Some(team) = draft.teams.get(at) else {
            return Vec::new();
        };
        let of = self.areas.get(at);
        let paths = team.paths.iter().enumerate();
        let mut paths: Vec<_> = paths
            .map(|(n, path)| (path.as_str(), of.and_then(|of| of.get(n)).copied()))
            .collect();
        paths.sort_by_key(|&(path, files)| (Reverse(files), path));
        paths
    }
}

/// What the user is choosing a team for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picking {
    /// The one that this team joins.
    Join(u64),
    /// The one that `paths` of the team `from` go to.
    Send { from: u64, paths: BTreeSet<String> },
    /// The one that is the other half of a team of another project.
    Share(Offer),
}

impl Picking {
    /// The team it comes from, if it is one of these.
    const fn from(&self) -> Option<u64> {
        match self {
            Self::Join(from) | Self::Send { from, .. } => Some(*from),
            Self::Share(_) => None,
        }
    }
}

/// All that the screen shows.
pub struct Shown<'a> {
    /// The name of the project.
    pub project: &'a str,
    pub draft: &'a Draft,
    pub counts: Option<&'a Counts>,
    pub picking: Option<&'a Picking>,
    /// What just happened.
    pub note: Option<&'a str>,
    pub keys: &'a TeamKeys,
    /// The goals of each team.
    pub goals: Option<&'a Goals>,
}

/// The id of the card of team `card`.
pub fn node_of(card: u64) -> String {
    format!("{TEAM}{card}")
}

/// The team of card `node`.
pub fn team_of(node: &str) -> Option<u64> {
    node.strip_prefix(TEAM)?.parse().ok()
}

fn action(id: &str, label: &str, key: &str) -> Value {
    json!({ "id": id, "label": label, "key": card_key(key) })
}

/// An action that asks for a line of text, with `hint` while it is empty.
fn asking(id: &str, label: &str, key: &str, hint: &str) -> Value {
    let mut asks = action(id, label, key);
    asks["input"] = json!(true);
    asks["placeholder"] = json!(cut_chars(hint, MAX_MENU_TEXT));
    asks
}

/// The end of `path`, which says more than its start.
fn end_of(path: &str) -> String {
    let long = path.chars().count();
    if long <= PATH_CHARS {
        return path.to_owned();
    }
    let end: String = path.chars().skip(long - PATH_CHARS + 1).collect();
    format!("…{end}")
}

impl Shown<'_> {
    /// The nodes, edges and first line of the map.
    pub fn map(&self) -> Value {
        let teams = &self.draft.teams;
        let cards = teams.iter().enumerate();
        let mut nodes = vec![self.project_card()];
        nodes.extend(cards.map(|(at, team)| self.team_card(at, team)));
        let link =
            |team: &Team| json!({ "from": PROJECT, "to": node_of(team.card), "style": MUTED });
        let edges: Vec<Value> = teams.iter().map(link).collect();
        json!({
            "nodes": nodes,
            "edges": edges,
            "summary": self.summary(),
        })
    }

    fn summary(&self) -> Vec<Value> {
        let picked = self.picking.and_then(|picking| {
            let name = |team: u64| Some(&self.draft.team(team)?.name);
            Some(match picking {
                Picking::Join(from) => format!("Join {} with which team?", name(*from)?),
                Picking::Send { from, paths } => format!(
                    "Send {} of {} to which team?",
                    count(paths.len(), "path"),
                    name(*from)?
                ),
                Picking::Share(offer) => {
                    let project = name_in(&offer.with.project);
                    format!("Which team works on {} of {project}?", offer.team)
                }
            })
        });
        if let Some(question) = picked {
            return vec![span(&question, WARN)];
        }
        let teams = count(self.draft.teams.len(), "team");
        let mut line = if self.in_use().is_some() {
            let path = format!("{} › ", self.project);
            let all = span("all teams", DEFAULT);
            vec![span(&path, MUTED), all, span(&format!("   {teams}"), MUTED)]
        } else {
            vec![span(&teams, DEFAULT)]
        };
        if let Some(note) = self.note {
            line.push(span(&format!("   {note}"), INFO));
        }
        line
    }

    /// The goals of each team, when the teams on the screen are those that
    /// count: the screen then lists them, and asks for no yes.
    fn in_use(&self) -> Option<&Goals> {
        let confirmed = !self.draft.is_changed() && self.draft.confirmed() > 0;
        self.goals.filter(|_| confirmed)
    }

    fn goals_of(goals: &Goals, team: &Team) -> usize {
        let id = team.id.as_ref();
        id.and_then(|id| goals.get(id)).copied().unwrap_or(0)
    }

    /// What the card of the project says about its teams.
    fn about(&self) -> Vec<Vec<Value>> {
        if let Some(goals) = self.in_use() {
            let teams = self.draft.teams.iter();
            let busy = teams.filter(|team| Self::goals_of(goals, team) > 0).count();
            let teams = count(self.draft.teams.len(), "team");
            return vec![
                vec![span(&teams, MUTED)],
                vec![span(&format!("{busy} with work"), MUTED)],
            ];
        }
        let counting = match self.draft.confirmed() {
            0 => "no team counts yet".to_owned(),
            teams => format!("{} in use", count(teams, "team")),
        };
        let mut lines = vec![vec![span(&counting, MUTED)]];
        if let Some(counts) = self.counts {
            let left = format!("{} in no team", count(counts.none, "file"));
            lines.push(vec![span(&left, MUTED)]);
        }
        if self.draft.is_changed() {
            let key = &self.keys.accept;
            lines.push(vec![span(&format!("Needs you: {key} to use these"), WARN)]);
        }
        lines
    }

    fn project_card(&self) -> Value {
        let lines = self.about();
        let actions = if self.picking.is_some() {
            vec![action(CANCEL, "cancel", &self.keys.cancel)]
        } else {
            self.of_all()
        };
        json!({
            "id": PROJECT,
            "title": cut_chars(self.project, MAX_TEXT),
            "actions": actions,
            "card": {
                "label": "PROJECT", "border": "double", "style": INFO, "lines": lines,
                "place": { "column": 0, "row": 0 },
            },
        })
    }

    /// What every card can do.
    fn of_all(&self) -> Vec<Value> {
        let keys = self.keys;
        let mut all = vec![
            action(ACCEPT, "use these", &keys.accept),
            asking(NEW, "new", &keys.new, "Name of the new team"),
        ];
        if self.draft.can_undo() {
            all.push(action(UNDO, "undo", &keys.undo));
        }
        all.push(action(SUGGEST, "suggest again", &keys.suggest));
        all
    }

    fn team_card(&self, at: usize, team: &Team) -> Value {
        let paths = self.counts.map_or_else(
            || Counts::default().paths(self.draft, at),
            |counts| counts.paths(self.draft, at),
        );
        let files: Option<usize> = paths.iter().map(|(_, files)| *files).sum();
        let files = files.map(|files| count(files, "file")).unwrap_or_default();
        let has = match paths.as_slice() {
            [] => "no folder yet".to_owned(),
            [(path, _)] => end_of(path),
            [(path, _), others @ ..] => format!("{} +{}", end_of(path), others.len()),
        };
        let from = self.picking.and_then(Picking::from) == Some(team.card);
        let (status, style) = if from {
            ("this one", WARN)
        } else if self.draft.is_draft(team) {
            ("draft", WARN)
        } else {
            ("", MUTED)
        };
        let (column, row) = slot(team.place);
        let second = match self.in_use().map(|goals| Self::goals_of(goals, team)) {
            Some(0) => span("no goal", MUTED),
            Some(goals) => span(&count(goals, "goal"), DEFAULT),
            None => span(&has, MUTED),
        };
        let mut lines = vec![vec![span(&files, MUTED)], vec![second]];
        if let Some(with) = &team.with {
            let other = format!("with {}", name_in(&with.project));
            lines.push(vec![span(&other, MUTED)]);
        }
        json!({
            "id": node_of(team.card),
            "title": cut_chars(&team.name, MAX_TEXT),
            "actions": self.of_team(team, from),
            "card": {
                "label": "TEAM",
                "border": FOLDER,
                "style": if from { WARN } else { DEFAULT },
                "status": span(status, style),
                "lines": lines,
                "place": { "column": column, "row": row },
            },
        })
    }

    fn of_team(&self, team: &Team, from: bool) -> Vec<Value> {
        let keys = self.keys;
        if let Some(picking) = self.picking {
            let cancel = action(CANCEL, "cancel", &keys.cancel);
            let label = match picking {
                Picking::Join(_) => "join with this one",
                Picking::Send { .. } => "send to this one",
                Picking::Share(_) => "this one",
            };
            return if from {
                vec![cancel]
            } else {
                vec![action(PICK, label, ""), cancel]
            };
        }
        let mut can = vec![
            action(OPEN, "open", ""),
            asking(RENAME, "rename", &keys.rename, &team.name),
            action(JOIN, "join", &keys.join),
            action(WITH, "with a project", &keys.with),
            asking(ADD, "add", &keys.add, "A folder or file, such as src/ui"),
            action(REMOVE, "remove", &keys.remove),
        ];
        can.extend(self.of_all());
        can
    }
}

#[cfg(test)]
#[path = "areas_cards_tests.rs"]
mod tests;
