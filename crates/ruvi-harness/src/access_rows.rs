//! What the window shows where the user writes a command for an agent that
//! asked for access (harness decision `0102`). Only lines; `access_view`
//! asks the daemon and takes the keys.

use ruvi_plugin_sdk::protocol::{Span, Style};
use serde::Deserialize;

use crate::chat_output::clean;
use crate::mode::span;
use crate::team_list::Access;

/// Says whose the words are, so that they never read as the harness's own.
pub const ITS_WORDS: &str = "Written by the agent. It is only text, nothing runs it:";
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
}

/// A command that can be allowed, as `access/check` says it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Checked {
    pub command: String,
    /// Names what the daemon saw. The answer has it.
    pub seen: String,
    /// The files it names that are not as in the user's project.
    pub differs: Vec<String>,
}

/// What `<CR>` on a line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Nothing.
    Text,
    Once,
    Always,
    /// Writes another command.
    Change,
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
    format!("{} asks for access", clean(&access.id))
}

/// What the agent wrote, as a quote.
#[must_use]
pub fn quoted(access: &Access) -> String {
    format!("“{}”", clean(&access.why))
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
        Page::Allow(checked) => allow(&mut screen, checked),
    }
    screen
}

fn allow(screen: &mut Screen, checked: &Checked) {
    screen.text("Allow exactly this command?", Style::Normal);
    screen.blank();
    screen.text(clean(&checked.command), Style::Accent);
    screen.blank();
    for path in &checked.differs {
        let note = format!(
            "{} is not the same in your project. Read it before you allow it.",
            clean(path)
        );
        screen.text(note, Style::Warn);
    }
    if !checked.differs.is_empty() {
        screen.blank();
    }
    screen.text(LIMITS, Style::Muted);
    screen.blank();
    screen.choice("Only this time", Row::Once);
    screen.choice("Always in this project", Row::Always);
    screen.choice("Change the command", Row::Change);
    screen.choice("Deny", Row::Deny);
    // A second <CR> by accident must not allow a file nobody read.
    let safe = checked.differs.is_empty();
    screen.start_on(if safe { Row::Once } else { Row::Change });
}

#[cfg(test)]
#[path = "access_rows_tests.rs"]
pub(crate) mod tests;
