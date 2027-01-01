//! What the window of what the agents used shows.

use super::*;

const COLS: u16 = 60;

fn chat(title: &str) -> ChatStats {
    ChatStats {
        id: "claude-1".to_owned(),
        title: title.to_owned(),
        turns: 2,
        input: 1200,
        cache_read: 3600,
        output: 300,
        ..ChatStats::default()
    }
}

fn page(chats: Vec<ChatStats>) -> View {
    let mut open = Open {
        view: 1,
        cols: Some(COLS),
        chats,
    };
    open.render()
}

fn text(line: &[ruvi_plugin_sdk::protocol::Span]) -> String {
    line.iter().map(|span| span.text.as_str()).collect()
}

fn texts(lines: &[Vec<ruvi_plugin_sdk::protocol::Span>]) -> Vec<String> {
    lines.iter().map(|line| text(line)).collect()
}

#[test]
fn all_chats_come_first_and_every_line_fits() {
    let long = "A title that is much longer than the room that the window has for it";
    let page = page(vec![chat("Fix the counter"), chat(long)]);
    let lines = texts(&page.lines);
    assert!(lines[0].trim_start().starts_with("new input"), "{lines:?}");
    assert!(lines[1].starts_with("All chats"), "{lines:?}");
    assert!(
        lines[1].ends_with("2.4k         7.2k      600"),
        "{lines:?}"
    );
    assert!(lines[2].starts_with("Fix the counter"), "{lines:?}");
    for line in &lines {
        assert_eq!(crate::fit::width(line), usize::from(COLS), "{line}");
    }
    assert_eq!(page.selectable, Some(vec![1, 2, 3]));
    assert_eq!(page.details.len(), 3);
}

#[test]
fn the_text_below_says_what_was_wasted_and_added() {
    let busy = ChatStats {
        unknown_turns: 1,
        denied_calls: 1,
        repeated_calls: 3,
        estimated_wasted: 400,
        failed_tests: 1,
        estimated_added: 2500,
        output_reads: 2,
        truncated: true,
        ..chat("Busy")
    };
    let page = page(vec![busy, chat("Calm")]);
    let busy = texts(&page.details[1].lines);
    assert_eq!(
        busy,
        [
            "2 turns, 1 without numbers · 75% of the input from the cache",
            "Wasted calls: 1 refused, 3 repeated, about 400 tokens",
            "The harness added about 2.5k tokens · 2 long outputs read on",
            "1 failed test run · A record is full: later turns are missing",
        ]
    );
    let calm = texts(&page.details[2].lines);
    assert_eq!(calm[0], "2 turns · 75% of the input from the cache");
    assert!(calm.contains(&"No wasted calls".to_owned()));
}

/// Zero would say that it cost nothing.
#[test]
fn a_chat_without_numbers_says_so() {
    let silent = ChatStats {
        input: 0,
        cache_read: 0,
        output: 0,
        unknown_turns: 2,
        ..chat("Silent")
    };
    let page = page(vec![silent]);
    assert_eq!(text(&page.lines[2]).matches('?').count(), 3);
    assert!(!texts(&page.details[1].lines)[0].contains('%'));
}

#[test]
fn no_chat_yet_says_when_numbers_come() {
    let page = page(Vec::new());
    assert_eq!(texts(&page.lines), [NONE_YET]);
    assert!(!page.list);
}
