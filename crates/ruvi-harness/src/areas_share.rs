//! A team that works on two projects, on the screen of the teams (harness
//! decision `0153`): the window that asks which project, and what another
//! Ruvi offers to share.

use std::hash::{DefaultHasher, Hash, Hasher};

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::worktrees::project_key;
use ruvi_harnessd::{MAX_NAME_CHARS, Partner};
use ruvi_plugin_sdk::protocol::{Span, Style, UiPendingItem, View, ViewId, ViewKind};

use crate::agents_map_cards::project_name;
use crate::areas_draft::Team;
use crate::chat::one_line;
use crate::fit;
use crate::mode::{choices, span, view_key};
use crate::other_ruvis_join::Others;
use crate::other_ruvis_said::KIND_TEAM;
use crate::singleton_float::FloatState;
use crate::team_list::Area;

/// What the window sends for the key that takes a line.
pub const CHOOSE: &str = "choose";
/// The key that does.
const CHOOSE_KEY: &str = "<CR>";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 60;
const HEIGHT: u8 = 60;
/// Columns between a choice and what is said of it.
const GAP: usize = 2;
/// Said of a project in the window.
const NOW: &str = "as now";
const OPEN: &str = "open";
const NOT_OPEN: &str = "not open";
/// What sharing a team does today, in lines that fit the window.
const MEANS: [&str; 3] = [
    "So far this only joins the two teams.",
    "Each goal still stays in one project,",
    "and no agent sees the other project.",
];

/// A team that another project shares with this one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// The other project, and its team.
    pub with: Partner,
    /// What the user calls that team.
    pub team: String,
}

impl Offer {
    /// What a new team for it is called: as there, unless one of `here` is.
    fn name_among(&self, here: &[Team]) -> String {
        if here.iter().all(|team| team.name != self.team) {
            return self.team.clone();
        }
        let project = name_in(&self.with.project);
        cut_chars(&format!("{} of {project}", self.team), MAX_NAME_CHARS)
    }

    /// Its line in the pending list.
    pub fn item(&self) -> UiPendingItem {
        let mut hasher = DefaultHasher::new();
        (&self.with.project, &self.with.team).hash(&mut hasher);
        UiPendingItem {
            // No id of a goal or a plan is like this.
            id: format!("shared team {:016x}", hasher.finish()),
            kind: KIND_TEAM.to_owned(),
            text: one_line(&format!("{}: share this team?", self.team)),
            place: one_line(name_in(&self.with.project)),
        }
    }
}

/// The name of the project that `key` is of: a key ends with a hash.
pub fn name_in(key: &str) -> &str {
    key.rsplit_once('-').map_or(key, |(name, _)| name)
}

/// The teams that `others` share with the project `own`, without those that
/// one of its teams `here` is the other half of.
pub fn offers(others: &Others, own: &str, here: &[&Area]) -> Vec<Offer> {
    let mut found = Vec::new();
    for (project, there) in others {
        let project = project_key(project);
        for team in &there.teams {
            let shares = team.with.as_ref();
            // One that names a team here answers an offer of this project.
            if shares.is_none_or(|with| with.project != own || with.team.is_some()) {
                continue;
            }
            let with = Partner {
                project: project.clone(),
                team: Some(team.id.clone()),
            };
            if here.iter().all(|area| area.with.as_ref() != Some(&with)) {
                let team = team.name.clone();
                found.push(Offer { with, team });
            }
        }
    }
    found
}

/// What a line of the window does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Only says something.
    Text,
    /// The team of this card works with that project, or with none.
    With(u64, Option<Partner>),
    /// A new team here, with this name, is the other half.
    New(Offer, String),
    /// The user picks the team here that is the other half.
    Pick(Offer),
    NotNow,
}

/// A line of the window: what it does, its text, and what is said of it.
type Row = (Choice, String, String);

/// The open window.
pub struct Asks {
    view: ViewId,
    cols: Option<u16>,
    title: String,
    rows: Vec<Row>,
}

impl Asks {
    fn new(title: String, rows: Vec<Row>) -> Self {
        Self {
            view: ViewId(0),
            cols: None,
            title,
            rows,
        }
    }

    /// Asks which project `team` of the project `own` works with. `None` when
    /// there is none to choose.
    pub fn which(team: &Team, own: &str, others: &Others) -> Option<Self> {
        let now = team.with.as_ref();
        let mut rows: Vec<Row> = Vec::new();
        for project in others.keys() {
            let key = project_key(project);
            let is_now = now.filter(|with| with.project == key);
            // The one it has keeps the team there that it joined.
            let with = is_now.cloned().unwrap_or(Partner {
                project: key,
                team: None,
            });
            let said = if is_now.is_some() { NOW } else { OPEN };
            let choice = Choice::With(team.card, Some(with));
            rows.push((choice, one_line(&project_name(project)), said.to_owned()));
        }
        let listed = |with: &&Partner| {
            let mut keys = others.keys();
            keys.any(|project| project_key(project) == with.project)
        };
        if let Some(with) = now.filter(|with| !listed(with)) {
            let choice = Choice::With(team.card, Some(with.clone()));
            rows.push((
                choice,
                name_in(&with.project).to_owned(),
                NOT_OPEN.to_owned(),
            ));
        }
        if rows.is_empty() {
            return None;
        }
        let said = if now.is_none() { NOW } else { "" };
        let alone = Choice::With(team.card, None);
        rows.push((alone, format!("only {}", one_line(own)), said.to_owned()));
        let title = format!("{} works with which project?", one_line(&team.name));
        Some(Self::new(title, rows))
    }

    /// Asks what to do with `offer`, in a project with the teams `here`.
    pub fn share(offer: &Offer, here: &[Team]) -> Self {
        let text = |line: &str| (Choice::Text, line.to_owned(), String::new());
        let mut rows: Vec<Row> = MEANS.into_iter().map(text).collect();
        rows.push(text(""));
        let name = offer.name_among(here);
        let new = Choice::New(offer.clone(), name.clone());
        rows.push((new, "New team here".to_owned(), one_line(&name)));
        if !here.is_empty() {
            let pick = Choice::Pick(offer.clone());
            rows.push((pick, "Use one of these".to_owned(), "pick it".to_owned()));
        }
        rows.push((
            Choice::NotNow,
            "Not now".to_owned(),
            "stays in the list".to_owned(),
        ));
        let project = name_in(&offer.with.project);
        let title = format!("{project} shares the team {}", one_line(&offer.team));
        Self::new(title, rows)
    }

    /// What the line `at` does.
    pub fn choice(&self, at: usize) -> Option<&Choice> {
        self.rows.get(at).map(|(choice, ..)| choice)
    }

    fn line(&self, (choice, text, said): &Row) -> Vec<Span> {
        if *choice == Choice::Text {
            return vec![span(text.as_str(), Style::Muted)];
        }
        let long = self.rows.iter().filter(|(row, ..)| *row != Choice::Text);
        let long = long.map(|(_, text, _)| fit::width(text)).max().unwrap_or(0);
        let wide = self.cols.map_or(long + GAP, |cols| {
            usize::from(cols).saturating_sub(fit::width(said))
        });
        vec![
            span(fit::column(text, wide), Style::Normal),
            span(said.as_str(), Style::Muted),
        ]
    }
}

impl FloatState for Asks {
    fn view_id(&self) -> ViewId {
        self.view
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id;
    }

    fn cols(&self) -> Option<u16> {
        self.cols
    }

    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }

    fn render(&mut self) -> View {
        let selectable = choices(&self.rows, |(choice, ..)| *choice == Choice::Text);
        View {
            kind: ViewKind::Float,
            title: Some(self.title.clone()),
            lines: self.rows.iter().map(|row| self.line(row)).collect(),
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            cursor: selectable.first().copied(),
            selectable: Some(selectable),
            keys: vec![view_key(CHOOSE_KEY, CHOOSE, "choose")],
            ..View::default()
        }
    }
}

#[cfg(test)]
#[path = "areas_share_tests.rs"]
mod tests;
