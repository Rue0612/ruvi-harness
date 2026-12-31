//! The lines of the window with the saved chats.

use std::collections::HashSet;

use ruvi_plugin_sdk::protocol::{Span, Style};
use serde::Deserialize;

use crate::chat_output::clean;
use crate::chats_view::age;
use crate::fit;
use crate::mode::span;

/// Columns between the parts of a line.
const GAP: usize = 2;
/// A title is cut to what the window has left, and never to less than this.
const LEAST_TITLE_COLUMNS: usize = 12;
/// Stands for the title of a chat whose first message has no text.
pub const NO_MESSAGE: &str = "no message yet";
/// Stands for the age of a chat whose agent runs.
const RUNNING: &str = "running";
/// Marks a chat with work that waits for the user's review.
const TO_REVIEW: &str = "to review";

/// A chat, as `chat/list` tells it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub id: String,
    pub title: Option<String>,
    pub last_used: u64,
    pub running: bool,
}

/// Single-line sanitized title, or [`NO_MESSAGE`] when there is none.
pub fn display_title(title: Option<&str>) -> String {
    match title {
        Some(title) => clean(title).replace('\n', " "),
        None => NO_MESSAGE.to_owned(),
    }
}

/// One line for each chat: its agent, when it was used, a mark when it is one
/// of those `to_review`, and its first
/// message, cut to the `cols` columns of the window when Ruvi says them.
pub fn lines(
    chats: &[Saved],
    to_review: &HashSet<String>,
    now: u64,
    cols: Option<u16>,
) -> Vec<Vec<Span>> {
    let when = |chat: &Saved| {
        if chat.running {
            RUNNING.to_owned()
        } else {
            age(chat.last_used, now)
        }
    };
    let widest = |of: &dyn Fn(&Saved) -> usize| chats.iter().map(of).max().unwrap_or(0) + GAP;
    let ids = widest(&|chat| fit::width(&chat.id));
    let whens = widest(&|chat| fit::width(&when(chat)));
    // No room is taken while none is marked.
    let marked = chats.iter().any(|chat| to_review.contains(&chat.id));
    let marks = if marked {
        fit::width(TO_REVIEW) + GAP
    } else {
        0
    };
    let room = cols.map_or(usize::MAX, |cols| {
        let room = usize::from(cols).saturating_sub(ids + whens + marks);
        room.max(LEAST_TITLE_COLUMNS)
    });
    let line = |chat: &Saved| {
        let style = if chat.running {
            Style::Info
        } else {
            Style::Muted
        };
        let mut line = vec![
            span(fit::pad(&chat.id, ids), Style::Normal),
            span(fit::pad(&when(chat), whens), style),
        ];
        if marked {
            let waits = to_review.contains(&chat.id);
            let mark = if waits { TO_REVIEW } else { "" };
            line.push(span(fit::pad(mark, marks), Style::Warn));
        }
        let title = fit::cut_end(&display_title(chat.title.as_deref()), room);
        let style = if chat.title.is_some() {
            Style::Normal
        } else {
            Style::Muted
        };
        line.push(span(title, style));
        line
    };
    chats.iter().map(line).collect()
}
