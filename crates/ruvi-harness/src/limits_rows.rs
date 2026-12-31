//! What the window of spending limits shows (harness decision `0057`): what
//! was spent and may be, and the values to pick from. Only lines;
//! `limits_view` asks the daemon and takes the keys.

use ruvi_harnessd::spend_format::{format_tokens, format_usd, reached_soft_warning};
use ruvi_plugin_sdk::protocol::{Span, Style};
use serde::{Deserialize, Serialize};

use crate::chat_output::clean;
use crate::fit;
use crate::mode::span;

/// The smallest limit offered, in USD microdollars ($1) and in tokens.
const SMALLEST_COST: u64 = 1_000_000;
const SMALLEST_TOKENS: u64 = 100_000;
/// The offered limits go 1, 2, 5, 10, 20, 50 and so on.
const STEPS: [u64; 3] = [1, 2, 5];
/// How many limits above the one there is are offered.
const HIGHER: usize = 3;
const NO_LIMIT: &str = "no limit";
const NEAR_LIMIT: &str = "near limit";
const LIMIT_REACHED: &str = "limit reached";
/// Columns of the parts of a line.
const NAME_COLUMNS: usize = 21;
const ABOUT_COLUMNS: usize = 20;
/// Narrower than this, what a line is about says too little to be shown.
const LEAST_ABOUT_COLUMNS: usize = 12;
/// A name is never cut to less.
const LEAST_NAME_COLUMNS: usize = 12;

/// A figure of one agent, or of all together.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Used {
    pub used: u64,
    #[serde(default)]
    pub cap: Option<u64>,
}

/// A figure of each new agent.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct New {
    #[serde(default)]
    pub cap: Option<u64>,
    /// The user chose none, and an agent table of the config sets one.
    #[serde(default)]
    pub from_config: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Both<T> {
    pub cost: T,
    pub tokens: T,
    /// Tokens read again from a cache. No limit counts them, only the cost.
    #[serde(default)]
    pub cached: u64,
}

/// One running agent.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Running {
    pub id: String,
    pub cost: Used,
    pub tokens: Used,
    #[serde(default)]
    pub cached: u64,
}

/// The `limit/list` answer.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Limits {
    pub all: Both<Used>,
    pub each: Both<New>,
    #[serde(default)]
    pub agent: Option<Running>,
}

/// Whose limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Whose {
    Agent,
    All,
    Each,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Figure {
    Cost,
    Tokens,
}

impl Figure {
    fn show(self, value: u64) -> String {
        match self {
            Self::Cost => format_usd(value),
            Self::Tokens => format!("{} tokens", format_tokens(value)),
        }
    }
}

/// What `<CR>` on a line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Nothing.
    Text,
    /// Shows the values to pick from.
    Open(Whose),
    /// Takes the value; `None` is no limit.
    Pick(Figure, Option<u64>),
}

/// The lines of the window, and what each one does.
#[derive(Debug, Default)]
pub struct Screen {
    pub lines: Vec<Vec<Span>>,
    pub rows: Vec<Row>,
}

impl Screen {
    fn add(&mut self, line: Vec<Span>, row: Row) {
        self.lines.push(line);
        self.rows.push(row);
    }

    fn text(&mut self, text: &str, style: Style) {
        self.add(vec![span(text, style)], Row::Text);
    }
}

/// One line of the list of limits, before its columns are known.
struct Entry {
    name: &'static str,
    about: String,
    value: String,
    style: Style,
    row: Row,
}

/// The columns of the names and of what each is about, in a window of `cols`
/// columns whose longest value takes `value`. `None` for what each is about
/// when there is no room for it.
fn columns(cols: Option<u16>, value: usize) -> (usize, Option<usize>) {
    let Some(cols) = cols.map(usize::from) else {
        return (NAME_COLUMNS, Some(ABOUT_COLUMNS));
    };
    let about = cols.saturating_sub(NAME_COLUMNS + value);
    if about >= LEAST_ABOUT_COLUMNS {
        return (NAME_COLUMNS, Some(about.min(ABOUT_COLUMNS)));
    }
    let name = cols.saturating_sub(value);
    (name.clamp(LEAST_NAME_COLUMNS, NAME_COLUMNS), None)
}

/// `$0.81 of $1.00, near limit`, or what was used when there is no limit.
fn spent(figure: Figure, used: Used) -> (String, Style) {
    let over = used.cap.is_some_and(|cap| used.used >= cap);
    let near = used
        .cap
        .is_some_and(|cap| reached_soft_warning(used.used, cap));
    let mut value = match used.cap {
        Some(cap) => {
            let used = match figure {
                Figure::Cost => format_usd(used.used),
                Figure::Tokens => format_tokens(used.used),
            };
            format!("{used} of {}", figure.show(cap))
        }
        None => format!("{}, {NO_LIMIT}", figure.show(used.used)),
    };
    let style = if over {
        value.push_str(", ");
        value.push_str(LIMIT_REACHED);
        Style::Warn
    } else if near {
        value.push_str(", ");
        value.push_str(NEAR_LIMIT);
        Style::Warn
    } else {
        Style::Normal
    };
    (value, style)
}

fn new_agents(figure: Figure, new: New) -> String {
    match new.cap {
        Some(cap) => figure.show(cap),
        None if new.from_config => "as in config.toml".to_owned(),
        None => NO_LIMIT.to_owned(),
    }
}

/// The lines of one who spends: money, tokens, and those read again from a
/// cache, when there are any.
fn spender(name: &'static str, about: &str, whose: Whose, figures: Both<Used>) -> Vec<Entry> {
    let row = Row::Open(whose);
    let entry = |name, about: &str, figure, used| {
        let (value, style) = spent(figure, used);
        Entry {
            name,
            about: about.to_owned(),
            value,
            style,
            row,
        }
    };
    let mut entries = vec![
        entry(name, about, Figure::Cost, figures.cost),
        entry("", "", Figure::Tokens, figures.tokens),
    ];
    if figures.cached > 0 {
        entries.push(Entry {
            name: "",
            about: String::new(),
            value: format!("{} cached, not counted", format_tokens(figures.cached)),
            style: Style::Muted,
            row,
        });
    }
    entries
}

fn each_new(each: Both<New>) -> Vec<Entry> {
    let entry = |name, about: &str, figure, new| Entry {
        name,
        about: about.to_owned(),
        value: new_agents(figure, new),
        style: Style::Muted,
        row: Row::Open(Whose::Each),
    };
    vec![
        entry(
            "Each new agent",
            "one limit for each",
            Figure::Cost,
            each.cost,
        ),
        entry("", "", Figure::Tokens, each.tokens),
    ]
}

/// Every limit, and what was spent of it, in a window of `cols` columns, when
/// Ruvi says how many it has.
#[must_use]
pub fn limits(of: &Limits, cols: Option<u16>) -> Screen {
    let mut groups = Vec::new();
    if let Some(agent) = &of.agent {
        let figures = Both {
            cost: agent.cost,
            tokens: agent.tokens,
            cached: agent.cached,
        };
        let id = clean(&agent.id);
        groups.push(spender("This agent", &id, Whose::Agent, figures));
    }
    let all = "All agents together";
    groups.push(spender(all, "today", Whose::All, of.all));
    groups.push(each_new(of.each));
    let values = groups.iter().flatten().map(|e| fit::width(&e.value));
    let (name, about) = columns(cols, values.max().unwrap_or(0));
    let mut screen = Screen::default();
    for group in groups {
        for entry in group {
            let mut line = vec![span(fit::column(entry.name, name), Style::Normal)];
            if let Some(columns) = about {
                line.push(span(fit::column(&entry.about, columns), Style::Muted));
            }
            line.push(span(entry.value, entry.style));
            screen.add(line, entry.row);
        }
        screen.text("", Style::Normal);
    }
    screen.text("Only you can change these. An agent can't.", Style::Muted);
    screen
}

/// The limits to pick from: every 1/2/5 step under the one there is that stays
/// above what was used, that one, and some above.
fn offered(smallest: u64, used: u64, cap: Option<u64>) -> Vec<u64> {
    let ladder =
        std::iter::successors(Some(smallest), |scale| scale.checked_mul(10)).flat_map(|scale| {
            STEPS
                .iter()
                .filter_map(move |step| scale.checked_mul(*step))
        });
    let floor = cap.unwrap_or(0).max(used);
    let under: Vec<u64> = cap
        .map(|cap| {
            ladder
                .clone()
                .take_while(|value| *value < cap)
                .filter(|value| *value > used)
                .collect()
        })
        .unwrap_or_default();
    let higher = ladder.filter(|value| *value > floor).take(HIGHER);
    under.into_iter().chain(cap).chain(higher).collect()
}

/// What the window of values is called.
#[must_use]
pub const fn title(whose: Whose) -> &'static str {
    match whose {
        Whose::Agent => "Limit of this agent",
        Whose::All => "Limit of all agents together",
        Whose::Each => "Limit of each new agent",
    }
}

/// The values to pick from for `whose`.
#[must_use]
pub fn pick(of: &Limits, whose: Whose) -> Screen {
    let mut screen = Screen::default();
    for figure in [Figure::Cost, Figure::Tokens] {
        let (used, cap) = figures(of, whose, figure);
        let (name, smallest) = match figure {
            Figure::Cost => ("money", SMALLEST_COST),
            Figure::Tokens => ("tokens", SMALLEST_TOKENS),
        };
        if figure == Figure::Tokens {
            screen.text("", Style::Normal);
        }
        let name = match used {
            Some(used) => format!("{name}, {} used", figure.show(used)),
            None => name.to_owned(),
        };
        screen.text(&name, Style::Muted);
        // Nothing is "now" while each agent table of the config has its own.
        let from_config = whose == Whose::Each && from_config(of, figure);
        let mut values: Vec<Option<u64>> = offered(smallest, used.unwrap_or(0), cap)
            .into_iter()
            .map(Some)
            .collect();
        if whose != Whose::All {
            values.push(None);
        }
        for value in values {
            let text = value.map_or_else(|| NO_LIMIT.to_owned(), |value| figure.show(value));
            let mut line = vec![span(format!("  {text:NAME_COLUMNS$}"), Style::Normal)];
            if value == cap && !from_config {
                line.push(span("now", Style::Ok));
            }
            screen.add(line, Row::Pick(figure, value));
        }
    }
    screen.text("", Style::Normal);
    match whose {
        Whose::Agent => {
            screen.text("Counts at once, while this agent runs.", Style::Muted);
            screen.text(
                "A stopped agent goes on with your next message.",
                Style::Muted,
            );
        }
        Whose::All => screen.text("Counts at once, and is kept.", Style::Muted),
        Whose::Each => screen.text(
            "For agents that start from now on, and is kept.",
            Style::Muted,
        ),
    }
    screen
}

/// The [`Row::Pick`] marked `now` for `whose` and `figure`, or `None` when
/// `config.toml` holds per-agent values instead of one chosen cap.
#[must_use]
pub(crate) fn current_row(of: &Limits, whose: Whose, figure: Figure) -> Option<Row> {
    if whose == Whose::Each && from_config(of, figure) {
        return None;
    }
    let (_, cap) = figures(of, whose, figure);
    Some(Row::Pick(figure, cap))
}

fn from_config(of: &Limits, figure: Figure) -> bool {
    match figure {
        Figure::Cost => of.each.cost.from_config,
        Figure::Tokens => of.each.tokens.from_config,
    }
}

/// What was used, when something was, and the limit there is.
fn figures(of: &Limits, whose: Whose, figure: Figure) -> (Option<u64>, Option<u64>) {
    let used = |both: Used| (Some(both.used), both.cap);
    match (whose, figure) {
        (Whose::Each, Figure::Cost) => (None, of.each.cost.cap),
        (Whose::Each, Figure::Tokens) => (None, of.each.tokens.cap),
        (Whose::All, Figure::Cost) => used(of.all.cost),
        (Whose::All, Figure::Tokens) => used(of.all.tokens),
        (Whose::Agent, figure) => of.agent.as_ref().map_or((None, None), |agent| {
            used(match figure {
                Figure::Cost => agent.cost,
                Figure::Tokens => agent.tokens,
            })
        }),
    }
}

#[cfg(test)]
#[path = "limits_rows_tests.rs"]
mod tests;
