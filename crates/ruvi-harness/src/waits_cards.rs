//! What the window of everything that waits says (harness decision `0137`):
//! a card for each request, always whole, and a line for each thing that
//! opens somewhere else.

use std::collections::HashMap;

use ruvi_harnessd::config::KeysConfig;
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::{
    ChatBlockRef, Span, Style, TabRef, View, ViewCard, ViewKey, ViewKind,
};

use crate::fit;
use crate::mode::{span, view_key};
use crate::team_asks::{body, card, heading};
use crate::team_list::Ask;
use crate::team_map_cards::need_you;
use crate::waits_list::{Everything, Opens, Request};

/// What the window sends for its keys.
pub const ALLOW: &str = "allow";
pub const DENY: &str = "deny";
pub const SEND: &str = "send";
pub const OPEN: &str = "open";
const OPEN_KEY: &str = "<CR>";

/// Size of the window, in percent of the screen: it covers the map.
const WHOLE: u8 = 100;
/// Columns of what a line is, before what it says.
const LABEL_COLUMNS: usize = 9;
/// Between a text and its place at the right end.
const GAP: usize = 2;
/// Beside the text of a request, inside its box.
const MARGIN: &str = " ";

const NOTHING: &str = "Nothing waits for you here.";
pub const TOO_LONG: &str = "It is too long to show whole, so it can't be allowed.";

/// How far the user's answer to a request is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Chosen, and not sent.
    Marked(bool),
    Sending(bool),
    /// The daemon has it.
    Sent(bool),
    /// It did not arrive, and why. The request waits again.
    Failed(String),
}

/// The answers, by the id of the request. One that is not here has none.
pub type Answers = HashMap<String, Answer>;

/// What the window shows.
pub struct Shown<'a> {
    /// The project or team that it is about.
    pub name: &'a str,
    pub all: &'a Everything,
    pub answers: &'a Answers,
    /// The columns of the window, when Ruvi says them.
    pub cols: Option<usize>,
    pub keys: &'a KeysConfig,
}

/// Whether all of `ask` can be shown: the same limit as in a chat.
pub fn can_allow(ask: &Ask) -> bool {
    let nowhere = ChatBlockRef {
        tab: TabRef(0),
        block: 0,
    };
    card(ask, nowhere).is_some()
}

/// The window.
pub fn view(shown: &Shown<'_>) -> View {
    let (lines, cards) = lines(shown);
    let number = shown.all.len();
    let title = if number == 0 {
        shown.name.to_owned()
    } else {
        format!("{}: {}", shown.name, need_you(number))
    };
    View {
        // Ruvi cuts a float to its lines, and the map would show under them.
        kind: ViewKind::PanelRight,
        title: Some(title),
        lines,
        width: Some(WHOLE),
        height: Some(WHOLE),
        list: true,
        keys: keys(shown),
        cards,
        ..View::default()
    }
}

/// How many answers are chosen and not sent.
fn marked(shown: &Shown<'_>) -> usize {
    let requests = shown.all.requests.iter();
    let answers = requests.filter_map(|one| shown.answers.get(&one.id));
    let marks = answers.filter(|answer| matches!(answer, Answer::Marked(_)));
    marks.count()
}

fn keys(shown: &Shown<'_>) -> Vec<ViewKey> {
    let mut keys = Vec::new();
    if !shown.all.requests.is_empty() {
        keys.push(ViewKey {
            // Ruvi sends it only for a card that the user could read.
            reads: true,
            ..view_key(&shown.keys.allow_call, ALLOW, "allow once")
        });
        keys.push(view_key(&shown.keys.deny_call, DENY, "deny"));
    }
    let marked = marked(shown);
    if marked > 0 {
        keys.push(view_key(
            &shown.keys.send_answers,
            SEND,
            &format!("send {marked}"),
        ));
    }
    if shown.all.len() > 0 {
        keys.push(view_key(OPEN_KEY, OPEN, "open it"));
    }
    keys
}

fn lines(shown: &Shown<'_>) -> (Vec<Vec<Span>>, Vec<ViewCard>) {
    let Everything { requests, opens } = shown.all;
    let (mut lines, mut cards) = (Vec::new(), Vec::new());
    let mut add = |lines: &mut Vec<Vec<Span>>, id: &str, waits: bool, card: Vec<Vec<Span>>| {
        let first = lines.len();
        lines.extend(card);
        cards.push(ViewCard {
            id: id.to_owned(),
            first,
            last: lines.len() - 1,
            waits,
        });
    };
    if !requests.is_empty() {
        lines.push(heading_line(shown));
    }
    for one in requests {
        let answer = shown.answers.get(&one.id);
        let waits = matches!(answer, None | Some(Answer::Failed(_)));
        add(&mut lines, &one.id, waits, request(one, answer, shown));
        lines.push(Vec::new());
    }
    if !opens.is_empty() {
        lines.push(vec![span("Open one after the other", Style::Title)]);
    }
    for one in opens {
        add(&mut lines, &one.id, true, opened(one, shown.cols));
    }
    if shown.all.len() == 0 {
        lines.push(vec![span(NOTHING, Style::Muted)]);
    }
    (lines, cards)
}

/// How many of the requests that still wait have an answer.
fn heading_line(shown: &Shown<'_>) -> Vec<Span> {
    let is_gone = |one: &&Request| {
        let answer = shown.answers.get(&one.id);
        matches!(answer, Some(Answer::Sending(_) | Answer::Sent(_)))
    };
    let requests = &shown.all.requests;
    let left = requests.len() - requests.iter().filter(is_gone).count();
    let marked = marked(shown);
    vec![
        span("Answer here", Style::Title),
        span(
            format!("  {marked} of {left} answered, nothing sent yet"),
            Style::Muted,
        ),
    ]
}

/// `left`, and `place` at the right end or on a row of its own.
fn placed(left: Vec<Span>, place: &str, cols: Option<usize>) -> Vec<Vec<Span>> {
    let place = span(place, Style::Muted);
    let used: usize = left.iter().map(|one| fit::width(&one.text)).sum();
    let needs = used + GAP + fit::width(&place.text);
    let gap = match cols {
        Some(cols) if needs > cols => return vec![left, vec![place]],
        Some(cols) => GAP + cols - needs,
        None => GAP,
    };
    let mut line = left;
    line.extend([span(" ".repeat(gap), Style::Normal), place]);
    vec![line]
}

fn request(one: &Request, answer: Option<&Answer>, shown: &Shown<'_>) -> Vec<Vec<Span>> {
    let title = vec![span(show_hidden(&heading(&one.ask)), Style::Title)];
    let mut lines = placed(title, &one.place, shown.cols);
    lines.push(reason(one));
    if can_allow(&one.ask) {
        for (label, text) in body(&one.ask) {
            lines.extend(boxed(label, &show_hidden(&text), shown.cols));
        }
    } else {
        lines.push(vec![span(TOO_LONG, Style::Error)]);
    }
    if let Some(Answer::Failed(why)) = answer {
        let why = format!("Your answer did not arrive: {}", show_hidden(why));
        lines.push(vec![span(why, Style::Error)]);
    }
    lines.push(answer_line(one, answer, shown.keys));
    lines
}

/// What the agent wrote before the call: only its word, so always a quote.
fn reason(one: &Request) -> Vec<Span> {
    let agent = show_hidden(&one.agent);
    if one.ask.reason.is_empty() {
        return vec![span(format!("{agent} gave no reason"), Style::Warn)];
    }
    vec![
        span(format!("{agent} says: "), Style::Muted),
        span(format!("“{}”", show_hidden(&one.ask.reason)), Style::Normal),
    ]
}

/// One line of the request in as many rows as it needs, on a ground of its
/// own.
fn boxed(label: &'static str, text: &str, cols: Option<usize>) -> Vec<Vec<Span>> {
    let ground = |text: String, style| Span {
        bg: Some(Style::Background),
        ..span(text, style)
    };
    let whole = format!("{label}{text}");
    let room = cols.map(|cols| cols.saturating_sub(2 * MARGIN.len()).max(1));
    let rows = room.map_or_else(|| vec![whole.clone()], |room| fit::rows(&whole, room));
    let mut label = label;
    let row = |row: String| {
        // The label is on the first row, unless the window is tiny.
        let start = std::mem::take(&mut label);
        let start = if row.starts_with(start) { start } else { "" };
        let rest = &row[start.len()..];
        let rest = match room {
            Some(room) => fit::pad(rest, room - fit::width(start)) + MARGIN,
            None => rest.to_owned(),
        };
        vec![
            ground(format!("{MARGIN}{start}"), Style::Muted),
            ground(rest, Style::Normal),
        ]
    };
    rows.into_iter().map(row).collect()
}

const fn word(allow: bool) -> &'static str {
    if allow { "allow once" } else { "deny" }
}

fn answer_line(one: &Request, answer: Option<&Answer>, keys: &KeysConfig) -> Vec<Span> {
    let key = |key: &str, does: &str| {
        [
            span(format!("{key} "), Style::Key),
            span(does, Style::Normal),
        ]
    };
    match answer {
        Some(Answer::Marked(true)) => vec![span("✓ Allow once", Style::Ok)],
        Some(Answer::Marked(false)) => vec![span("✗ Deny", Style::Error)],
        Some(Answer::Sending(allow)) => {
            vec![span(format!("Sending: {}", word(*allow)), Style::Muted)]
        }
        Some(Answer::Sent(allow)) => vec![span(format!("Sent: {}", word(*allow)), Style::Muted)],
        None | Some(Answer::Failed(_)) => {
            let mut line = vec![span("Your answer:  ", Style::Warn)];
            if can_allow(&one.ask) {
                line.extend(key(&keys.allow_call, "Allow once   "));
            }
            line.extend(key(&keys.deny_call, "Deny"));
            line
        }
    }
}

fn opened(one: &Opens, cols: Option<usize>) -> Vec<Vec<Span>> {
    // It opens whole elsewhere, so here its end can go.
    let taken = LABEL_COLUMNS + GAP + fit::width(&one.place);
    let text = match cols.and_then(|cols| cols.checked_sub(taken)) {
        Some(room) => fit::cut_end(&one.text, room),
        None => one.text.clone(),
    };
    let left = vec![
        span(fit::pad(one.label, LABEL_COLUMNS), Style::Warn),
        span(text, Style::Normal),
    ];
    placed(left, &one.place, cols)
}

#[cfg(test)]
#[path = "waits_cards_tests.rs"]
mod tests;
