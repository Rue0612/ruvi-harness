//! The window with the folders and files of one team (harness decision
//! `0044`), over the map of the teams.

use std::collections::BTreeSet;

use ruvi_harnessd::config::TeamKeys;
use ruvi_plugin_sdk::protocol::{Style, View, ViewId, ViewKind};

use crate::agents_map_cards::count;
use crate::areas_cards::Counts;
use crate::areas_draft::Draft;
use crate::fit;
use crate::mode::{span, view_key};
use crate::singleton_float::FloatHandle;

/// What the window sends.
pub const MARK: &str = "mark";
pub const SPLIT: &str = "split";
pub const SEND: &str = "send";
pub const TAKE_OUT: &str = "take-out";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 80;
const HEIGHT: u8 = 70;
/// Before a marked path, and before any other.
const MARKED: &str = "● ";
const NOT_MARKED: &str = "  ";
/// Columns between a path and its files.
const GAP: usize = 2;
/// A path is never cut to less.
const LEAST_PATH_COLUMNS: usize = 12;

/// The open window.
pub struct Window {
    pub view: u64,
    /// The columns of the window, when Ruvi says them.
    pub cols: Option<u16>,
    /// The team it shows.
    pub team: u64,
    pub marked: BTreeSet<String>,
    /// The path on each of its lines.
    pub lines: Vec<String>,
}

impl Window {
    /// The window again, for `cols` columns, when that changes a line.
    pub fn refit(
        &mut self,
        cols: u16,
        draft: &Draft,
        counts: Option<&Counts>,
        keys: &TeamKeys,
    ) -> Option<View> {
        let (team, marked) = (self.team, &self.marked);
        let (before, _) = list(draft, counts, team, marked, keys, self.cols)?;
        self.cols = Some(cols);
        let (view, _) = list(draft, counts, team, marked, keys, self.cols)?;
        (view.lines != before.lines).then_some(view)
    }

    /// Marks the path on `line`, or takes its mark.
    pub fn mark(&mut self, line: usize) {
        if let Some(path) = self.lines.get(line)
            && !self.marked.remove(path)
        {
            self.marked.insert(path.clone());
        }
    }

    /// The paths a key is for: the marked ones, or else the one on `line`.
    pub fn chosen(&self, line: usize) -> BTreeSet<String> {
        if self.marked.is_empty() {
            self.lines.get(line).cloned().into_iter().collect()
        } else {
            self.marked.clone()
        }
    }
}

impl FloatHandle for Window {
    fn view_id(&self) -> ViewId {
        ViewId(self.view)
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id.0;
    }

    fn cols(&self) -> Option<u16> {
        self.cols
    }

    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }
}

/// The window of team `team`, and the path on each line. `None` when the team
/// is gone. Long paths are cut to `cols` columns, when Ruvi says them.
pub fn list(
    draft: &Draft,
    counts: Option<&Counts>,
    team: u64,
    marked: &BTreeSet<String>,
    keys: &TeamKeys,
    cols: Option<u16>,
) -> Option<(View, Vec<String>)> {
    let at = draft.teams.iter().position(|one| one.card == team)?;
    let none = Counts::default();
    let paths = counts.unwrap_or(&none).paths(draft, at);
    let files = |files: Option<usize>| files.map(|files| count(files, "file")).unwrap_or_default();
    let long = paths.iter().map(|(path, _)| fit::width(path)).max();
    let after = paths.iter().map(|(_, n)| fit::width(&files(*n))).max();
    let most = cols.map_or(usize::MAX, |cols| {
        let taken = fit::width(MARKED) + GAP + after.unwrap_or(0);
        let room = usize::from(cols).saturating_sub(taken);
        room.max(LEAST_PATH_COLUMNS)
    });
    let width = long.unwrap_or(0).min(most) + GAP;
    let line = |(path, n): &(&str, Option<usize>)| {
        let mark = marked.contains(*path);
        let style = if mark { Style::Accent } else { Style::Normal };
        vec![
            span(if mark { MARKED } else { NOT_MARKED }, Style::Warn),
            span(fit::pad(&fit::cut_start(path, most), width), style),
            span(files(*n), Style::Muted),
        ]
    };
    let view = View {
        kind: ViewKind::Float,
        title: Some(format!("Team {}", draft.teams[at].name)),
        lines: paths.iter().map(line).collect(),
        width: Some(WIDTH),
        height: Some(HEIGHT),
        list: true,
        keys: vec![
            view_key(&keys.mark, MARK, "mark"),
            view_key(&keys.split, SPLIT, "split"),
            view_key(&keys.send, SEND, "send to a team"),
            view_key(&keys.take_out, TAKE_OUT, "take out"),
        ],
        ..View::default()
    };
    let lines = paths.iter().map(|(path, _)| (*path).to_owned()).collect();
    Some((view, lines))
}
