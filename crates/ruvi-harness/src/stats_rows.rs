//! The lines of the window of what agents used.

use ruvi_harnessd::chat_stats::ChatStats;
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_harnessd::spend_format::format_tokens;
use ruvi_plugin_sdk::protocol::{Span, Style, ViewDetail};

use crate::fit;
use crate::mode::span;

const ALL: &str = "All chats";
/// The names of the columns after the title.
const COLUMNS: [&str; 3] = ["new input", "from cache", "output"];
/// In the place of a number that nobody gave.
const UNKNOWN: &str = "?";
/// Between two facts on a line.
const BETWEEN: &str = " · ";
const FULL: &str = "A record is full: later turns are missing";
/// Columns between the parts of a line.
const GAP: usize = 3;
/// A title is never cut to less.
const LEAST_TITLE_COLUMNS: usize = 20;
/// Lines of the table before its first choice: the names of the columns.
pub(crate) const BEFORE_FIRST: usize = 1;

/// Whether no turn has numbers.
const fn is_unknown(of: &ChatStats) -> bool {
    of.turns == of.unknown_turns
}

fn figures(of: &ChatStats) -> [String; 3] {
    [of.input, of.cache_read, of.output].map(|tokens| {
        if is_unknown(of) {
            UNKNOWN.to_owned()
        } else {
            format_tokens(tokens)
        }
    })
}

/// The names of the columns, all chats together and each of `chats`, in a
/// window of `cols` columns.
pub(crate) fn table(chats: &[ChatStats], cols: Option<u16>) -> Vec<Vec<Span>> {
    let all = ChatStats::sum(chats);
    let titles = chats.iter().map(|chat| (show_hidden(&chat.title), chat));
    let rows: Vec<_> = std::iter::once((ALL.to_owned(), &all))
        .chain(titles)
        .map(|(title, of)| (title, figures(of)))
        .collect();
    let widths: [usize; 3] = std::array::from_fn(|at| {
        let cells = rows.iter().map(|(_, cells)| fit::width(&cells[at]));
        cells.max().unwrap_or(0).max(COLUMNS[at].len())
    });
    let taken: usize = widths.iter().map(|width| width + GAP).sum();
    let longest = rows.iter().map(|(title, _)| fit::width(title)).max();
    let room = cols.map_or(longest.unwrap_or(0), |cols| {
        usize::from(cols).saturating_sub(taken)
    });
    let room = room.max(LEAST_TITLE_COLUMNS);
    let line = |title: &str, cells: [&str; 3], title_style, style| {
        let title = fit::pad(&fit::cut_end(title, room), room);
        let mut line = vec![span(title, title_style)];
        for (cell, width) in cells.into_iter().zip(widths) {
            line.push(span(format!("{cell:>0$}", width + GAP), style));
        }
        line
    };
    let mut lines = vec![line("", COLUMNS, Style::Muted, Style::Muted)];
    for (at, (title, cells)) in rows.iter().enumerate() {
        let style = if at == 0 { Style::Title } else { Style::Normal };
        lines.push(line(
            title,
            cells.each_ref().map(String::as_str),
            style,
            style,
        ));
    }
    lines
}

/// What shows about all chats together, which are on line `first`, and about
/// each of `chats`, on the lines after it.
pub(crate) fn details(chats: &[ChatStats], first: usize) -> Vec<ViewDetail> {
    let all = ChatStats::sum(chats);
    let detail = |(line, of)| ViewDetail {
        line,
        lines: about(of),
    };
    (first..)
        .zip(std::iter::once(&all).chain(chats))
        .map(detail)
        .collect()
}

/// `1 turn`, `2 turns`.
fn count(number: u64, one: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {one}{plural}")
}

/// At most four lines: Ruvi cuts more in a small window.
fn about(of: &ChatStats) -> Vec<Vec<Span>> {
    let mut lines = vec![
        vec![span(turns(of), Style::Normal)],
        vec![span(wasted(of), Style::Normal)],
        vec![span(added(of), Style::Normal)],
    ];
    let mut last = Vec::new();
    if of.failed_tests > 0 {
        let failed = count(of.failed_tests, "failed test run");
        last.push(span(failed, Style::Normal));
    }
    if of.truncated {
        let gap = if last.is_empty() { "" } else { BETWEEN };
        last.push(span(format!("{gap}{FULL}"), Style::Warn));
    }
    if !last.is_empty() {
        lines.push(last);
    }
    lines
}

/// The turns, and how much of what was sent came from the provider's cache.
fn turns(of: &ChatStats) -> String {
    let turns = count(of.turns, "turn");
    let turns = match of.unknown_turns {
        0 => turns,
        unknown => format!("{turns}, {unknown} without numbers"),
    };
    let parts: Vec<_> = std::iter::once(turns).chain(cache(of)).collect();
    parts.join(BETWEEN)
}

fn cache(of: &ChatStats) -> Option<String> {
    const PERCENT: u128 = 100;
    let (new, cached) = (u128::from(of.input), u128::from(of.cache_read));
    let part = (cached * PERCENT).checked_div(new + cached)?;
    let written = match of.cache_write {
        0 => String::new(),
        tokens => format!(", {} written to it", format_tokens(tokens)),
    };
    Some(format!("{part}% of the input from the cache{written}"))
}

fn added(of: &ChatStats) -> String {
    let tokens = format_tokens(of.estimated_added);
    let added = format!("The harness added about {tokens} tokens");
    if of.output_reads == 0 {
        return added;
    }
    let reads = count(of.output_reads, "long output");
    format!("{added}{BETWEEN}{reads} read on")
}

fn wasted(of: &ChatStats) -> String {
    let calls = [
        (of.denied_calls, "refused"),
        (of.failed_calls, "failed"),
        (of.repeated_calls, "repeated"),
    ];
    let some = calls.iter().filter(|(calls, _)| *calls > 0);
    let some: Vec<_> = some.map(|(calls, why)| format!("{calls} {why}")).collect();
    if some.is_empty() {
        return "No wasted calls".to_owned();
    }
    let tokens = format_tokens(of.estimated_wasted);
    format!("Wasted calls: {}, about {tokens} tokens", some.join(", "))
}
