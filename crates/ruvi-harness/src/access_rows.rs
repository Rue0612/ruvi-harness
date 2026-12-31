//! What the window shows where the user writes a command for an agent that
//! asked for access (harness decision `0102`), or reads what changed in the
//! files of one that they allowed before (decision `0112`). Only lines; `access_view`
//! asks the daemon and takes the keys.

use ruvi_harnessd::allowed::change::{Change, Kind, Line};
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::{Span, Style};
use serde::Deserialize;

use crate::chat_output::clean;
use crate::mode::span;
use crate::team_list::Access;

/// Says whose the words are, so that they never read as the harness's own.
pub const ITS_WORDS: &str = "Written by the agent. It is only text, nothing runs it:";
/// Over a command that stopped, since a file of it is another one now.
pub const HAS_CHANGED: &str = "A command you allowed has changed";
pub const NOT_AS_ALLOWED: &str = "A file it names is not as it was when you allowed it.";
/// How a tab shows, which Ruvi would write as a code.
const TAB: &str = "→   ";
const LIMITS: &str = "Runs with no network and can only change the agent's worktree.";

/// What the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    /// The agent's words, and the field for the command.
    Write {
        /// Why the last command can't be allowed.
        problem: Option<String>,
        /// That command: the field is empty again.
        wrote: Option<String>,
    },
    /// The daemon looks at the command, or takes the answer. Nothing can be
    /// chosen.
    Busy(String),
    /// The exact command, and what to do with it.
    Allow(Checked),
    /// Why a command that changed can't be allowed now.
    Stopped(String),
}

/// A command that can be allowed, as `access/check` says it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Checked {
    pub command: String,
    /// Names what the daemon saw. The answer has it.
    pub seen: String,
    /// The files it names that are not as in the user's project, or as they
    /// were when the user allowed it before.
    pub changes: Vec<Change>,
}

/// What `<CR>` on a line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Nothing.
    Text,
    /// Nothing, but the cursor stops there, so that a long change scrolls.
    Read,
    Once,
    Always,
    /// Writes another command.
    Change,
    /// Asks the daemon again.
    Again,
    Deny,
}

/// The window: its lines and what each one does.
#[derive(Debug, Default)]
pub struct Screen {
    pub title: String,
    pub lines: Vec<Vec<Span>>,
    pub rows: Vec<Row>,
    /// How many lines go above the field, when there is one.
    pub field: Option<usize>,
    /// The line it starts on.
    pub cursor: Option<usize>,
}

impl Screen {
    fn add(&mut self, text: impl Into<String>, style: Style, row: Row) {
        self.lines.push(vec![span(text, style)]);
        self.rows.push(row);
    }

    fn text(&mut self, text: impl Into<String>, style: Style) {
        self.add(text, style, Row::Text);
    }

    fn blank(&mut self) {
        self.text("", Style::Normal);
    }

    fn choice(&mut self, text: &str, row: Row) {
        self.add(text, Style::Normal, row);
    }

    /// Starts on the line of `row`.
    fn start_on(&mut self, row: Row) {
        self.cursor = self.rows.iter().position(|other| *other == row);
    }
}

/// The question, in the chat and in the title of the window.
#[must_use]
pub fn title(access: &Access) -> String {
    if access.command.is_some() {
        return HAS_CHANGED.to_owned();
    }
    format!("{} asks for access", clean(&access.id))
}

/// What the agent wrote, as a quote.
fn quoted(access: &Access) -> String {
    format!("“{}”", clean(&access.why))
}

/// What the request says: the agent's quote, or the command that changed.
#[must_use]
pub fn words(access: &Access) -> String {
    let command = access.command.as_deref();
    command.map_or_else(|| quoted(access), show_hidden)
}

/// The same with who says it, for the question.
#[must_use]
pub fn message(access: &Access) -> String {
    let words = words(access);
    if access.command.is_some() {
        return format!("{words}\n{NOT_AS_ALLOWED}");
    }
    format!("{ITS_WORDS}\n{words}")
}

/// The lines of `page` for the request `access`.
#[must_use]
pub fn screen(access: &Access, page: &Page) -> Screen {
    let mut screen = Screen {
        title: title(access),
        ..Screen::default()
    };
    screen.blank();
    match page {
        Page::Write { problem, wrote } => {
            screen.text(ITS_WORDS, Style::Muted);
            screen.text(quoted(access), Style::Normal);
            screen.blank();
            if let Some(problem) = problem {
                screen.text(format!("Not allowed: {}", clean(problem)), Style::Error);
            }
            if let Some(wrote) = wrote {
                screen.text(format!("You wrote: {}", clean(wrote)), Style::Muted);
                screen.blank();
            }
            screen.field = Some(screen.lines.len());
            screen.blank();
            screen.text(LIMITS, Style::Muted);
            screen.blank();
            screen.choice("Deny", Row::Deny);
            screen.start_on(Row::Deny);
        }
        Page::Busy(command) => {
            screen.text(clean(command), Style::Accent);
            screen.blank();
            screen.text("One moment…", Style::Muted);
        }
        Page::Allow(checked) => allow(&mut screen, checked, access.command.is_some()),
        Page::Stopped(problem) => {
            screen.text(words(access), Style::Accent);
            screen.blank();
            screen.text(format!("Not allowed: {}", clean(problem)), Style::Error);
            screen.blank();
            screen.choice("Look again", Row::Again);
            screen.choice("Deny", Row::Deny);
            screen.start_on(Row::Again);
        }
    }
    screen
}

/// The command alone, how its files are not what the user knows, and what to
/// do. `again` is for one that the user allowed before.
fn allow(screen: &mut Screen, checked: &Checked, again: bool) {
    screen.text("Allow exactly this command?", Style::Normal);
    screen.blank();
    screen.text(clean(&checked.command), Style::Accent);
    screen.blank();
    for change in &checked.changes {
        screen.text(told(change, again), Style::Warn);
        for line in &change.lines {
            let (text, style) = shown(line);
            screen.add(text, style, Row::Read);
        }
        screen.blank();
    }
    screen.text(LIMITS, Style::Muted);
    screen.blank();
    screen.choice("Only this time", Row::Once);
    if again {
        screen.choice("Always, with this new file", Row::Always);
    } else {
        screen.choice("Always in this project", Row::Always);
        screen.choice("Change the command", Row::Change);
    }
    screen.choice("Deny", Row::Deny);
    // A second <CR> by accident must not allow a file nobody read: it starts
    // where the reading does.
    let has_text = screen.rows.contains(&Row::Read);
    screen.start_on(match (has_text, checked.changes.is_empty()) {
        (true, _) => Row::Read,
        (false, true) => Row::Once,
        (false, false) => Row::Deny,
    });
}

/// What `change` is about, over its lines.
fn told(change: &Change, again: bool) -> String {
    let path = show_hidden(&change.path);
    let differs = match (change.was, again) {
        (Kind::Missing, true) => "was not there when you allowed this",
        (Kind::Missing, false) => "is not in your project",
        (_, true) => "is not as it was when you allowed this",
        (_, false) => "is not as it is in your project",
    };
    let now = match (change.now, change.was) {
        (Kind::Missing, _) => "It is not there now.",
        (Kind::Directory, _) => "It is a directory now.",
        (Kind::File, Kind::File) => "This is what differs:",
        (Kind::File, _) => "All of it is new:",
        (Kind::Other, _) => "It can't be read now.",
    };
    format!("{path} {differs}. {now}")
}

/// One line of a change. Everything in it shows, also what draws nothing.
fn shown(line: &Line) -> (String, Style) {
    let text = |mark: char, text: &str| {
        let parts: Vec<String> = text.split('\t').map(show_hidden).collect();
        format!("{mark}{}", parts.join(TAB))
    };
    match line {
        Line::Same(same) => (text(' ', same), Style::Normal),
        Line::Added(added) => (text('+', added), Style::Ok),
        Line::Removed(removed) => (text('-', removed), Style::Error),
        Line::Skipped(1) => ("… 1 more line, the same".to_owned(), Style::Muted),
        Line::Skipped(count) => (format!("… {count} more lines, the same"), Style::Muted),
    }
}

#[cfg(test)]
#[path = "access_rows_tests.rs"]
pub(crate) mod tests;
