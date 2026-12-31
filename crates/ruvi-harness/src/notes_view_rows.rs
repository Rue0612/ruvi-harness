//! The lines of the window of a project's notes.

use ruvi_harnessd::agent_memory_kept::KeptNote;
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::{Span, Style, ViewDetail};

use crate::chats_view::age;
use crate::fit;
use crate::mode::span;

/// Who wrote a note that no agent wrote.
const HARNESS: &str = "the harness";
/// In the place of the age of a note that no agent gets.
const NOT_USED: &str = "not used";
const WHY_NOT_USED: &str = "No agent gets this note: the one that wrote it broke a rule.";
/// Starts a line that names a place of the note.
const AT: &str = "at ";
/// Columns between the parts of a line.
const GAP: usize = 3;
/// A title is never cut to less.
const LEAST_TITLE_COLUMNS: usize = 20;
const MILLIS: u64 = 1000;

/// Whether every word of `asked` is in the note, in any case.
pub(crate) fn has(note: &KeptNote, asked: &str) -> bool {
    let text = &note.note;
    let whole = [&text.title, &text.text, &text.at.join("\n")].map(|part| part.to_lowercase());
    let has = |word: &str| whole.iter().any(|part| part.contains(word));
    asked.to_lowercase().split_whitespace().all(has)
}

/// One line for each note, in a window of `cols` columns: its title, who
/// wrote it and when, `now` in seconds since 1970.
pub(crate) fn titles(notes: &[&KeptNote], now: u64, cols: Option<u16>) -> Vec<Vec<Span>> {
    let who = |note: &KeptNote| show_hidden(note.agent.as_deref().unwrap_or(HARNESS));
    let when = |note: &KeptNote| {
        if note.quarantined {
            NOT_USED.to_owned()
        } else {
            age(note.at_ms / MILLIS, now)
        }
    };
    let title = |note: &KeptNote| show_hidden(&note.note.title);
    let widest = |of: &dyn Fn(&KeptNote) -> String| {
        let widths = notes.iter().map(|note| fit::width(&of(note)));
        widths.max().unwrap_or(0)
    };
    let (whos, whens) = (widest(&who), widest(&when));
    let longest = widest(&title);
    let room = cols.map_or(longest, |cols| {
        let room = usize::from(cols).saturating_sub(whos + whens + 2 * GAP);
        room.max(LEAST_TITLE_COLUMNS)
    });
    let line = |note: &&KeptNote| {
        let title = fit::pad(&fit::cut_end(&title(note), room), room + GAP);
        let who = fit::pad(&who(note), whos + GAP);
        let style = if note.quarantined {
            Style::Warn
        } else {
            Style::Muted
        };
        // The end of the line is at the edge of the window.
        let when = format!("{:>whens$}", when(note));
        vec![
            span(title, Style::Normal),
            span(who, Style::Muted),
            span(when, style),
        ]
    };
    notes.iter().map(line).collect()
}

/// Status shown in the reader for a note written by the harness.
const BY_HARNESS: &str = "Written by the harness from a test run.";

fn author(note: &KeptNote) -> String {
    show_hidden(note.agent.as_deref().unwrap_or(HARNESS))
}

fn when_text(note: &KeptNote, now: u64) -> String {
    if note.quarantined {
        NOT_USED.to_owned()
    } else {
        age(note.at_ms / MILLIS, now)
    }
}

/// What shows about each note while the cursor is on its title, which is on
/// line `first` for the first one.
pub(crate) fn details(notes: &[&KeptNote], first: usize) -> Vec<ViewDetail> {
    let detail = |(line, note): (usize, &&KeptNote)| {
        let mut lines = vec![vec![span(show_hidden(&note.note.title), Style::Title)]];
        if note.quarantined {
            lines.push(vec![span(WHY_NOT_USED, Style::Warn)]);
        }
        let text = note.note.text.lines();
        lines.extend(text.map(|line| vec![span(show_hidden(line), Style::Normal)]));
        let places = note.note.at.iter();
        lines.extend(places.map(|at| vec![span(format!("{AT}{}", show_hidden(at)), Style::Muted)]));
        ViewDetail { line, lines }
    };
    (first..).zip(notes).map(detail).collect()
}

/// All of `note` formatted for a scrollable read-only window: full title,
/// author, status, body lines, and places.
pub(crate) fn reader(note: &KeptNote, now: u64) -> Vec<Vec<Span>> {
    let mut lines = vec![vec![span(show_hidden(&note.note.title), Style::Title)]];
    let when_style = if note.quarantined {
        Style::Warn
    } else {
        Style::Muted
    };
    lines.push(vec![
        span(author(note), Style::Muted),
        span("   ", Style::Muted),
        span(when_text(note, now), when_style),
    ]);
    if note.quarantined {
        lines.push(vec![span(WHY_NOT_USED, Style::Warn)]);
    } else if note.agent.is_none() {
        lines.push(vec![span(BY_HARNESS, Style::Muted)]);
    }
    let body: Vec<_> = note
        .note
        .text
        .lines()
        .map(|line| vec![span(show_hidden(line), Style::Normal)])
        .collect();
    if !body.is_empty() {
        lines.push(Vec::new());
        lines.extend(body);
    }
    if !note.note.at.is_empty() {
        lines.push(Vec::new());
        lines.extend(
            note.note
                .at
                .iter()
                .map(|at| vec![span(format!("{AT}{}", show_hidden(at)), Style::Muted)]),
        );
    }
    lines
}
