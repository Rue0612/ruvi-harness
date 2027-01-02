//! What the window of everything that waits says (harness decision `0137`):
//! a card for each request, always whole, and a line for each thing that
//! opens somewhere else.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ruvi_harnessd::config::KeysConfig;
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::{
    ChatBlockRef, Span, Style, TabRef, View, ViewCard, ViewKey, ViewKind,
};

use crate::access_rows::{HAS_CHANGED, NOT_AS_ALLOWED};
use crate::access_view::Allowed;
use crate::fit;
use crate::mode::{span, view_key};
use crate::team_asks::{body, card, heading};
use crate::team_list::{Access, Ask};
use crate::team_map_cards::need_you;
use crate::waits_list::{Everything, Opens, Request, Takes, What};

/// What the window sends for its keys.
pub const ALLOW: &str = "allow";
pub const DENY: &str = "deny";
/// Opens the window where the user writes the command.
pub const WRITE: &str = "write";
/// Opens the one that shows what changed in a command they allowed.
pub const CHANGE: &str = "change";
pub const SEND: &str = "send";
pub const OPEN: &str = "open";
/// Confirms discarding unsent marks to open an item or switch scope.
pub const CONFIRM: &str = "confirm";
/// Cancels a pending discard confirmation and keeps unsent marks.
pub const CANCEL: &str = "cancel";
const OPEN_KEY: &str = "<CR>";

/// Size of the window, in percent of the screen: it covers the map.
const WHOLE: u8 = 100;
/// Columns of what a line is, before what it says.
const LABEL_COLUMNS: usize = 9;
/// Between a text and its place at the right end.
const GAP: usize = 2;
/// Narrower than this, the text is kept whole so the place wraps onto its own row.
const LEAST_TEXT_COLUMNS: usize = 12;
/// Beside the text of a request, inside its box.
const MARGIN: &str = " ";
/// What the time left is told in.
const MINUTE: Duration = Duration::from_secs(60);

const ASKS_ACCESS: &str = "Asks for access";
const YOU_WROTE: &str = "You wrote: ";
const NOTHING: &str = "Nothing waits for you here.";
pub const TOO_LONG: &str = "It is too long to show whole, so it can't be allowed.";

/// What the user answers to a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The call, once.
    Allow,
    Deny,
    /// The command that the user wrote or read in its window.
    Command(Allowed),
}

/// How far the user's answer to a request is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Chosen, and not sent.
    Marked(Choice),
    Sending(Choice),
    /// The daemon has it.
    Sent(Choice),
    /// It did not arrive, and why. The request waits again.
    Failed(String),
}

/// The answers, by the id of the request. One that is not here has none.
pub type Answers = HashMap<String, Answer>;

/// Pending navigation that would discard unsent marks if confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm<'a> {
    /// Opening a chat, review, plan, or other item.
    Open,
    /// Switching the window to another project or team named here.
    Switch(&'a str),
}

/// What the window shows.
pub struct Shown<'a> {
    /// The project or team that it is about.
    pub name: &'a str,
    pub all: &'a Everything,
    pub answers: &'a Answers,
    /// How many answers arrived since the window opened.
    pub sent: usize,
    /// The columns of the window, when Ruvi says them.
    pub cols: Option<usize>,
    pub keys: &'a KeysConfig,
    /// For the minutes that are left.
    pub now: Instant,
    /// Inline discard confirmation, when active.
    pub confirm: Option<Confirm<'a>>,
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

/// Counts of requests by answer state: `(marked, sending, sent, left)`.
fn counts(shown: &Shown<'_>) -> (usize, usize, usize, usize) {
    let (mut marked, mut sending, mut sent) = (0, 0, 0);
    for one in &shown.all.requests {
        match shown.answers.get(&one.id) {
            Some(Answer::Marked(_)) => marked += 1,
            Some(Answer::Sending(_)) => sending += 1,
            Some(Answer::Sent(_)) => sent += 1,
            None | Some(Answer::Failed(_)) => {}
        }
    }
    let left = shown.all.requests.len() - sending - sent;
    (marked, sending, sent, left)
}

fn keys(shown: &Shown<'_>) -> Vec<ViewKey> {
    let mut keys = Vec::new();
    let requests = &shown.all.requests;
    let has = |is: fn(&What) -> bool| requests.iter().any(|one| is(&one.what));
    if has(|what| matches!(what, What::Call { .. })) {
        keys.push(ViewKey {
            // Ruvi sends it only for a card that the user could read.
            reads: true,
            ..view_key(&shown.keys.allow_call, ALLOW, "allow once")
        });
    }
    if has(|what| matches!(what, What::Access(one) if one.command.is_none())) {
        let does = "write the command";
        keys.push(view_key(&shown.keys.write_command, WRITE, does));
    }
    if has(|what| matches!(what, What::Access(one) if one.command.is_some())) {
        let does = "see the change";
        keys.push(view_key(&shown.keys.show_change, CHANGE, does));
    }
    if !requests.is_empty() {
        keys.push(view_key(&shown.keys.deny_call, DENY, "deny"));
    }
    let (marked, _, _, _) = counts(shown);
    if marked > 0 {
        keys.push(view_key(
            &shown.keys.send_answers,
            SEND,
            &format!("send {marked}"),
        ));
    }
    if let Some(confirm) = &shown.confirm
        && marked > 0
    {
        let desc = match confirm {
            Confirm::Open => "discard & open",
            Confirm::Switch(_) => "discard & switch",
        };
        keys.push(view_key(OPEN_KEY, CONFIRM, desc));
        keys.push(view_key(&shown.keys.back, CANCEL, "cancel"));
    } else if shown.all.len() > 0 {
        let desc = if marked > 0 {
            format!("open (drops {marked})")
        } else {
            "open it".to_owned()
        };
        keys.push(view_key(OPEN_KEY, OPEN, &desc));
    }
    keys
}

/// Inline warning banner shown when navigation would discard unsent marks.
fn confirm_banner(confirm: &Confirm<'_>, marked: usize, keys: &KeysConfig) -> Vec<Vec<Span>> {
    let noun = if marked == 1 { "mark" } else { "marks" };
    let (prompt, action) = match confirm {
        Confirm::Open => (
            format!("Discard {marked} unsent {noun} to open this item?"),
            "Discard & open",
        ),
        Confirm::Switch(target) => (
            format!(
                "Discard {marked} unsent {noun} and switch to {}?",
                show_hidden(target)
            ),
            "Discard & switch",
        ),
    };
    let hints = vec![
        span(format!("{OPEN_KEY} "), Style::Key),
        span(format!("{action}   "), Style::Normal),
        span(format!("{} ", keys.back), Style::Key),
        span("Keep marks   ", Style::Normal),
        span(format!("{} ", keys.send_answers), Style::Key),
        span(format!("Send {marked}"), Style::Normal),
    ];
    vec![vec![span(prompt, Style::Warn)], hints, Vec::new()]
}

fn lines(shown: &Shown<'_>) -> (Vec<Vec<Span>>, Vec<ViewCard>) {
    let Everything { requests, opens } = shown.all;
    let (mut lines, mut cards) = (Vec::new(), Vec::new());
    let (marked, _, _, _) = counts(shown);
    if let Some(confirm) = &shown.confirm
        && marked > 0
    {
        lines.extend(confirm_banner(confirm, marked, shown.keys));
    }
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

/// How many of the requests that still wait have an answer, and how many
/// answers left since the window opened.
fn heading_line(shown: &Shown<'_>) -> Vec<Span> {
    let (marked, sending, _, left) = counts(shown);
    let mut parts = Vec::new();
    if left > 0 {
        parts.push(format!("{marked} of {left} answered"));
    }
    if sending + shown.sent == 0 {
        parts.push("nothing sent yet".to_owned());
    }
    for (count, word) in [(sending, "sending"), (shown.sent, "sent")] {
        if count > 0 {
            parts.push(format!("{count} {word}"));
        }
    }
    vec![
        span("Answer here", Style::Title),
        span(format!("  {}", parts.join(", ")), Style::Muted),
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
    let title = match &one.what {
        What::Call { ask, .. } => show_hidden(&heading(ask)),
        What::Access(access) if access.command.is_some() => HAS_CHANGED.to_owned(),
        What::Access(_) => ASKS_ACCESS.to_owned(),
    };
    let mut lines = placed(vec![span(title, Style::Title)], &one.place, shown.cols);
    match &one.what {
        What::Call { ask, .. } => lines.extend(call(&one.agent, ask, shown.cols)),
        What::Access(access) => lines.extend(wanted(access, answer, shown.cols)),
    }
    if let Some(Answer::Failed(why)) = answer {
        let why = format!("Your answer did not arrive: {}", show_hidden(why));
        lines.push(vec![span(why, Style::Error)]);
    }
    lines.extend(time_left(&one.what, answer, shown.now));
    lines.push(answer_line(&one.what, answer, shown.keys));
    lines
}

/// When `what` becomes a no by itself, if it does.
fn ends(what: &What) -> Option<Instant> {
    match what {
        What::Call {
            answer: Takes::Chat { until, .. },
            ..
        } => Some(*until),
        _ => None,
    }
}

/// How long until the minutes that a card of `all` tells are others.
pub fn next_minute(all: &Everything, now: Instant) -> Option<Duration> {
    let ends = all.requests.iter().filter_map(|one| ends(&one.what));
    let next = |end: Instant| {
        let left = end.saturating_duration_since(now);
        let over = Duration::new(left.as_secs() % MINUTE.as_secs(), left.subsec_nanos());
        // At a whole minute, or the last one: it goes when its chat says so.
        if over.is_zero() { MINUTE } else { over }
    };
    ends.map(next).min()
}

/// That no answer is a no, and how soon. A mark that isn't sent is none.
fn time_left(what: &What, answer: Option<&Answer>, now: Instant) -> Option<Vec<Span>> {
    let left = ends(what)?.saturating_duration_since(now);
    let minutes = left.as_secs_f64() / MINUTE.as_secs_f64();
    let within = format!("within {} min", minutes.ceil().max(1.0));
    let text = match answer {
        Some(Answer::Sending(_) | Answer::Sent(_) | Answer::Marked(Choice::Deny)) => return None,
        Some(Answer::Marked(_)) => format!("Not sent {within}, it is a no"),
        None | Some(Answer::Failed(_)) => format!("With no answer {within}, it is a no"),
    };
    Some(vec![span(text, Style::Muted)])
}

/// The reason of a call, and all of it.
fn call(agent: &str, ask: &Ask, cols: Option<usize>) -> Vec<Vec<Span>> {
    let mut lines = vec![reason(agent, &ask.reason)];
    if can_allow(ask) {
        for (label, text) in body(ask) {
            lines.extend(boxed(label, &show_hidden(&text), cols));
        }
    } else {
        lines.push(vec![span(TOO_LONG, Style::Error)]);
    }
    lines
}

/// What the agent wants a command for, and the one that the user chose for
/// it. Or the command that changed.
fn wanted(access: &Access, answer: Option<&Answer>, cols: Option<usize>) -> Vec<Vec<Span>> {
    if let Some(command) = &access.command {
        let why = vec![span(NOT_AS_ALLOWED, Style::Muted)];
        let command = boxed("", &show_hidden(command), cols);
        return std::iter::once(why).chain(command).collect();
    }
    let mut lines = vec![reason(&access.id, &access.why)];
    if let Some(Answer::Marked(choice) | Answer::Sending(choice) | Answer::Sent(choice)) = answer
        && let Choice::Command(allowed) = choice
    {
        lines.extend(boxed(YOU_WROTE, &show_hidden(&allowed.command), cols));
    }
    lines
}

/// What the agent wrote before the call, or to ask for a command: only its
/// word, so always a quote.
fn reason(agent: &str, why: &str) -> Vec<Span> {
    let agent = show_hidden(agent);
    if why.is_empty() {
        return vec![span(format!("{agent} gave no reason"), Style::Warn)];
    }
    vec![
        span(format!("{agent} says: "), Style::Muted),
        span(format!("“{}”", show_hidden(why)), Style::Normal),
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

const fn word(choice: &Choice) -> &'static str {
    match choice {
        Choice::Allow => "Allow once",
        Choice::Deny => "Deny",
        Choice::Command(Allowed { always: true, .. }) => "Always in this project",
        Choice::Command(_) => "Only this time",
    }
}

fn answer_line(what: &What, answer: Option<&Answer>, keys: &KeysConfig) -> Vec<Span> {
    let key = |key: &str, does: &str| {
        [
            span(format!("{key} "), Style::Key),
            span(does, Style::Normal),
        ]
    };
    match answer {
        Some(Answer::Marked(Choice::Deny)) => vec![span("✗ Deny", Style::Error)],
        Some(Answer::Marked(choice)) => vec![span(format!("✓ {}", word(choice)), Style::Ok)],
        Some(Answer::Sending(choice)) => {
            vec![span(format!("Sending: {}", word(choice)), Style::Muted)]
        }
        Some(Answer::Sent(choice)) => vec![span(format!("Sent: {}", word(choice)), Style::Muted)],
        None | Some(Answer::Failed(_)) => {
            let mut line = vec![span("Your answer:  ", Style::Warn)];
            line.extend(match what {
                What::Call { ask, .. } if !can_allow(ask) => Vec::new(),
                What::Call { .. } => key(&keys.allow_call, "Allow once   ").to_vec(),
                What::Access(one) if one.command.is_some() => {
                    key(&keys.show_change, "See the change   ").to_vec()
                }
                What::Access(_) => key(&keys.write_command, "Write the command   ").to_vec(),
            });
            line.extend(key(&keys.deny_call, "Deny"));
            line
        }
    }
}

fn opened(one: &Opens, cols: Option<usize>) -> Vec<Vec<Span>> {
    // It opens whole elsewhere, so here its end can go.
    let taken = LABEL_COLUMNS + GAP + fit::width(&one.place);
    let text = match cols.and_then(|cols| cols.checked_sub(taken)) {
        Some(room) if room >= LEAST_TEXT_COLUMNS => fit::cut_end(&one.text, room),
        _ => one.text.clone(),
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
