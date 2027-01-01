//! The lines of what is left of the user's plans, above what was used.

use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_harnessd::plan_left::{LimitLeft, PlanLeft};
use ruvi_plugin_sdk::protocol::{Span, Style};

use crate::fit;
use crate::mode::span;

const UNKNOWN: &str = "What is left is not known";
/// A limit with this much left or less stands out.
const LOW_PERCENT: u8 = 20;
const FULL: usize = 100;
/// Columns between the parts of a line.
const GAP: usize = 2;
/// Columns of a bar. Without room for the smallest there is none.
const LONGEST_BAR: usize = 30;
const SHORTEST_BAR: usize = 10;
/// A cell of a bar: what is left, and what is used.
const LEFT: &str = "━";
const USED: &str = "─";

/// A limit, in words.
struct Row {
    name: String,
    left: String,
    renews: String,
    percent: u8,
}

impl Row {
    fn of(limit: &LimitLeft) -> Self {
        let renews = limit.renews.as_ref();
        Self {
            name: show_hidden(&limit.name),
            left: format!("{}% left", limit.left_percent),
            renews: renews.map_or_else(String::new, |at| format!("renews {}", show_hidden(at))),
            percent: limit.left_percent,
        }
    }
}

/// The lines of `plans` in a window of `cols` columns, each plan with an
/// empty line after it.
pub(crate) fn lines(plans: &[PlanLeft], cols: Option<u16>) -> Vec<Vec<Span>> {
    let several = plans.len() > 1;
    let mut lines = Vec::new();
    for plan in plans {
        lines.push(heading(plan, several, cols));
        let rows: Vec<Row> = plan.limits.iter().map(Row::of).collect();
        if rows.is_empty() {
            lines.push(vec![span(UNKNOWN, Style::Muted)]);
        }
        lines.extend(bars(&rows, cols));
        lines.push(Vec::new());
    }
    lines
}

/// The plan, and how old the numbers are: the window doesn't ask again.
fn heading(plan: &PlanLeft, several: bool, cols: Option<u16>) -> Vec<Span> {
    let name = show_hidden(&plan.name);
    let agent = show_hidden(&plan.agent);
    let mut line = vec![span(name.clone(), Style::Title)];
    let mut taken = fit::width(&name);
    if several && agent != name {
        let agent = format!("{:GAP$}{agent}", "");
        taken += fit::width(&agent);
        line.push(span(agent, Style::Muted));
    }
    if let Some(at) = &plan.as_of {
        let at = format!("as of {}", show_hidden(at));
        let end = cols.map_or(0, usize::from);
        let gap = end.saturating_sub(taken + fit::width(&at)).max(GAP);
        line.push(span(format!("{:gap$}{at}", ""), Style::Muted));
    }
    line
}

fn bars(rows: &[Row], cols: Option<u16>) -> Vec<Vec<Span>> {
    let widest = |part: fn(&Row) -> &str| {
        let widths = rows.iter().map(|row| fit::width(part(row)));
        widths.max().unwrap_or(0)
    };
    let name = widest(|row| &row.name);
    let left = widest(|row| &row.left);
    let renews = widest(|row| &row.renews);
    let words = name + left + renews + 3 * GAP;
    let room = cols.map_or(LONGEST_BAR, |cols| usize::from(cols).saturating_sub(words));
    let bar = Some(room.min(LONGEST_BAR)).filter(|bar| *bar >= SHORTEST_BAR);
    let line = |row: &Row| {
        let style = if row.percent <= LOW_PERCENT {
            Style::Warn
        } else {
            Style::Normal
        };
        let mut line = vec![span(fit::pad(&row.name, name + GAP), Style::Normal)];
        if let Some(bar) = bar {
            // Rounded up: only an empty limit has an empty bar.
            let full = (usize::from(row.percent) * bar).div_ceil(FULL).min(bar);
            line.push(span(LEFT.repeat(full), style));
            line.push(span(USED.repeat(bar - full), Style::Muted));
            // The words end where the window does, as the numbers below.
            line.push(span(" ".repeat(GAP + room - bar), Style::Normal));
        }
        line.push(span(format!("{:>left$}", row.left), style));
        let end = renews + GAP;
        line.push(span(format!("{:>end$}", row.renews), Style::Muted));
        line
    };
    rows.iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(name: &str, left_percent: u8, renews: Option<&str>) -> LimitLeft {
        LimitLeft {
            name: name.to_owned(),
            left_percent,
            renews: renews.map(str::to_owned),
        }
    }

    fn plan(limits: Vec<LimitLeft>) -> PlanLeft {
        PlanLeft {
            agent: "acme".to_owned(),
            name: "Big plan".to_owned(),
            as_of: Some("18:40".to_owned()),
            limits,
        }
    }

    fn texts(plans: &[PlanLeft], cols: u16) -> Vec<String> {
        let text = |line: &Vec<Span>| line.iter().map(|span| span.text.as_str()).collect();
        lines(plans, Some(cols)).iter().map(text).collect()
    }

    #[test]
    fn a_bar_shows_what_is_left_and_when_it_renews() {
        let plan = plan(vec![
            limit("5 hours", 62, Some("at 21:40")),
            limit("Week", 9, Some("Mon at 09:00")),
        ]);
        let shown = texts(std::slice::from_ref(&plan), 60);
        assert_eq!(
            shown,
            [
                "Big plan                                         as of 18:40",
                "5 hours  ━━━━━━━━━━━━━───────  62% left      renews at 21:40",
                "Week     ━━──────────────────   9% left  renews Mon at 09:00",
                "",
            ]
        );
        let styles = lines(&[plan], Some(60));
        assert_eq!(styles[1][1].style, Style::Normal);
        assert_eq!(styles[2][1].style, Style::Warn);
    }

    #[test]
    fn words_come_before_bars_in_a_narrow_window() {
        let shown = texts(&[plan(vec![limit("Week", 50, Some("at 09:00"))])], 36);
        assert_eq!(shown[1], "Week  50% left  renews at 09:00");
    }

    #[test]
    fn a_plan_nobody_knows_about_says_so() {
        let shown = texts(&[plan(Vec::new())], 60);
        assert_eq!(shown[1], UNKNOWN);
    }

    #[test]
    fn several_plans_name_their_agents() {
        let other = PlanLeft {
            agent: "other".to_owned(),
            ..plan(Vec::new())
        };
        let shown = texts(&[plan(Vec::new()), other], 60);
        assert!(shown[0].starts_with("Big plan  acme"), "{shown:?}");
        assert!(shown[3].starts_with("Big plan  other"), "{shown:?}");
    }
}
