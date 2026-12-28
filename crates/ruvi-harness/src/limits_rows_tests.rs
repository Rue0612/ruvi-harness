use super::*;

const DOLLAR: u64 = 1_000_000;

fn used(used: u64, cap: Option<u64>) -> Used {
    Used { used, cap }
}

fn text(screen: &Screen) -> String {
    let lines = screen.lines.iter();
    let lines = lines.map(|line| line.iter().map(|s| s.text.as_str()).collect::<String>());
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn offers_the_next_steps_and_one_under_when_it_is_above_what_was_used() {
    let dollars = |used, cap: Option<u64>| {
        let offered = offered(DOLLAR, used, cap);
        offered.iter().map(|v| v / DOLLAR).collect::<Vec<_>>()
    };
    assert_eq!(dollars(DOLLAR * 81 / 100, Some(DOLLAR)), [1, 2, 5, 10]);
    assert_eq!(
        dollars(3 * DOLLAR, Some(25 * DOLLAR)),
        [20, 25, 50, 100, 200]
    );
    assert_eq!(dollars(7 * DOLLAR, None), [10, 20, 50]);
}

#[test]
fn all_agents_always_have_a_limit() {
    let of = Limits {
        agent: Some(Running {
            id: "claude-1".to_owned(),
            cost: used(810_000, Some(DOLLAR)),
            tokens: used(3_200, None),
            cached: 0,
        }),
        ..Limits::default()
    };
    let top = limits(&of, None);
    assert!(text(&top).contains("$0.81 of $1.00"), "{}", text(&top));
    assert!(text(&top).contains("3.2k tokens, no limit"));
    assert_eq!(top.rows[0], Row::Open(Whose::Agent));

    let unlimited = Row::Pick(Figure::Cost, None);
    assert!(pick(&of, Whose::Agent).rows.contains(&unlimited));
    assert!(!pick(&of, Whose::All).rows.contains(&unlimited));
}

#[test]
fn spent_labels_warning_and_normal_states_for_cost() {
    assert_eq!(
        spent(Figure::Cost, used(790_000, Some(DOLLAR))),
        ("$0.79 of $1.00".to_owned(), Style::Normal)
    );
    assert_eq!(
        spent(Figure::Cost, used(800_000, Some(DOLLAR))),
        ("$0.80 of $1.00, near limit".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Cost, used(990_000, Some(DOLLAR))),
        ("$0.99 of $1.00, near limit".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Cost, used(DOLLAR, Some(DOLLAR))),
        ("$1.00 of $1.00, limit reached".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Cost, used(1_250_000, Some(DOLLAR))),
        ("$1.25 of $1.00, limit reached".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Cost, used(0, Some(0))),
        ("$0.00 of $0.00, limit reached".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Cost, used(50_000, Some(0))),
        ("$0.05 of $0.00, limit reached".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Cost, used(500_000, None)),
        ("$0.50, no limit".to_owned(), Style::Normal)
    );
}

#[test]
fn spent_labels_warning_and_normal_states_for_tokens() {
    let cap = 100_000;
    assert_eq!(
        spent(Figure::Tokens, used(79_000, Some(cap))),
        ("79k of 100k tokens".to_owned(), Style::Normal)
    );
    assert_eq!(
        spent(Figure::Tokens, used(80_000, Some(cap))),
        ("80k of 100k tokens, near limit".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Tokens, used(99_000, Some(cap))),
        ("99k of 100k tokens, near limit".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Tokens, used(cap, Some(cap))),
        ("100k of 100k tokens, limit reached".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Tokens, used(120_000, Some(cap))),
        ("120k of 100k tokens, limit reached".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Tokens, used(0, Some(0))),
        ("0 of 0 tokens, limit reached".to_owned(), Style::Warn)
    );
    assert_eq!(
        spent(Figure::Tokens, used(3_200, None)),
        ("3.2k tokens, no limit".to_owned(), Style::Normal)
    );
}

#[test]
fn limits_screen_includes_warning_labels_and_styles() {
    let of = Limits {
        agent: Some(Running {
            id: "claude-1".to_owned(),
            cost: used(810_000, Some(DOLLAR)),
            tokens: used(100_000, Some(100_000)),
            cached: 0,
        }),
        all: Both {
            cost: used(500_000, Some(5 * DOLLAR)),
            tokens: used(0, Some(0)),
            cached: 0,
        },
        ..Limits::default()
    };
    let screen = limits(&of, None);
    let value_span = |row: usize| {
        let span = screen.lines[row].last().expect("value span");
        (span.text.as_str(), span.style)
    };
    assert_eq!(value_span(0), ("$0.81 of $1.00, near limit", Style::Warn));
    assert_eq!(
        value_span(1),
        ("100k of 100k tokens, limit reached", Style::Warn)
    );
    assert_eq!(value_span(3), ("$0.50 of $5.00", Style::Normal));
    assert_eq!(value_span(4), ("0 of 0 tokens, limit reached", Style::Warn));
}

#[test]
fn a_narrow_window_keeps_every_limit_on_one_line() {
    let of = Limits {
        agent: Some(Running {
            id: "claude-1".to_owned(),
            cost: used(810_000, Some(DOLLAR)),
            tokens: used(3_200, None),
            cached: 0,
        }),
        all: Both {
            cost: used(21 * DOLLAR, Some(25 * DOLLAR)),
            tokens: used(3_200, None),
            cached: 0,
        },
        ..Limits::default()
    };
    let widest = |cols| {
        let top = text(&limits(&of, Some(cols)));
        let rows = top.lines().filter(|line| !line.starts_with("Only you"));
        rows.map(crate::fit::width).max().unwrap_or(0)
    };
    for cols in [45, 55, 63, 90] {
        assert!(
            widest(cols) <= usize::from(cols),
            "{cols}: {}",
            widest(cols)
        );
    }
    let wide = text(&limits(&of, Some(90)));
    assert_eq!(wide, text(&limits(&of, None)));
    let narrow = text(&limits(&of, Some(55)));
    assert!(!narrow.contains("today"), "{narrow}");
    assert!(narrow.contains("$21.00 of $25.00, near limit"), "{narrow}");
}

/// What came from a cache has a line of its own under the tokens, with no
/// limit, and none when there was nothing.
#[test]
fn cached_tokens_are_shown_beside_the_limit() {
    let mut of = Limits::default();
    of.all.tokens = used(180_000, Some(2_000_000));
    assert!(!text(&limits(&of, None)).contains("cached"));
    of.all.cached = 4_000_000;
    let screen = limits(&of, None);
    let line = |at: usize| screen.lines[at].last().expect("a value");
    assert_eq!(line(1).text, "180k of 2M tokens");
    assert_eq!(line(2).text, "4M cached, not counted");
    assert_eq!(line(2).style, Style::Muted);
    assert_eq!(screen.rows[2], Row::Open(Whose::All));
}
