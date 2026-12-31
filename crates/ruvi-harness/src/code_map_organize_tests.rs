//! Tests for the window that asks how to organize the code map.

use super::*;

fn texts(page: &Page) -> Vec<String> {
    let line = |spans: &Vec<Span>| spans.iter().map(|span| span.text.as_str()).collect();
    view(page).lines.iter().map(line).collect()
}

#[test]
fn it_offers_three_ways_and_says_what_each_costs() {
    let ways = Page::Ways { problem: None };
    let shown = texts(&ways);
    let at = |text: &str| shown.iter().position(|line| line.contains(text)).unwrap();
    assert_eq!(
        view(&ways).selectable,
        Some(vec![
            at("no tokens"),
            at("an agent reads"),
            at("you say how")
        ])
    );
    assert_eq!(shown.last().map(String::as_str), Some(SAFE));
}

/// The daemon's problem may name what an agent wrote.
#[test]
fn a_problem_is_over_the_ways_without_hidden_characters() {
    let problem = Some("no\u{1b}[2J".to_owned());
    let shown = texts(&Page::Ways { problem });
    assert!(shown[1].starts_with("no") && !shown[1].contains('\u{1b}'));
}

#[test]
fn another_way_is_written_in_a_field_with_a_way_back() {
    let shown = view(&Page::Words);
    assert_eq!(shown.field.unwrap().label, LABEL);
    assert_eq!(shown.selectable, Some(vec![shown.lines.len() - 1]));
}

/// Nothing to choose: only closing it stops the agent.
#[test]
fn while_it_works_the_window_takes_no_key() {
    for (how, says) in [(How::Links, LINKS_WORK), (How::Jobs, AGENT_WORKS)] {
        let page = Page::Works(how);
        assert_eq!(texts(&page)[1], says);
        let shown = view(&page);
        assert!(shown.keys.is_empty() && !shown.list);
    }
}
