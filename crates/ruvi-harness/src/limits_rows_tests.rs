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
fn offers_all_lower_steps_above_used_and_next_steps_above_cap() {
    let dollars = |used, cap: Option<u64>| {
        let offered = offered(DOLLAR, used, cap);
        offered.iter().map(|v| v / DOLLAR).collect::<Vec<_>>()
    };
    assert_eq!(dollars(DOLLAR * 81 / 100, Some(DOLLAR)), [1, 2, 5, 10]);
    assert_eq!(
        dollars(3 * DOLLAR, Some(25 * DOLLAR)),
        [5, 10, 20, 25, 50, 100, 200]
    );
    assert_eq!(
        dollars(0, Some(100 * DOLLAR)),
        [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000]
    );
    // Steps at or below `used` are excluded.
    assert_eq!(
        dollars(10 * DOLLAR, Some(100 * DOLLAR)),
        [20, 50, 100, 200, 500, 1000]
    );
    // No lower steps when used already reached or passed the cap.
    assert_eq!(dollars(25 * DOLLAR, Some(25 * DOLLAR)), [25, 50, 100, 200]);
    assert_eq!(dollars(7 * DOLLAR, None), [10, 20, 50]);
    // Token ladder also offers all lower 1/2/5 steps above `used` down to SMALLEST_TOKENS.
    let k_tokens = |used_k: u64, cap_k: u64| {
        offered(SMALLEST_TOKENS, used_k * 1_000, Some(cap_k * 1_000))
            .iter()
            .map(|v| v / 1_000)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        k_tokens(200, 2_000),
        [500, 1_000, 2_000, 5_000, 10_000, 20_000]
    );
    // Very large caps stay bounded without overflow.
    let huge = offered(DOLLAR, 0, Some(u64::MAX));
    assert!(huge.len() <= 50, "got {} entries", huge.len());
    assert_eq!(huge.last().copied(), Some(u64::MAX));
}

#[test]
fn root_list_rows_fit_inside_80_column_terminal() {
    // On an 80-column terminal, Ruvi draws an 88%-wide float (70 cols) with
    // 2 border cols, 2 padding cols, and 2 list selection-marker cols => 64 text cols.
    const TEXT_WIDTH_80_COL: usize = 64;

    let of = Limits {
        agent: Some(Running {
            id: "claude-very-long-agent-identifier".to_owned(),
            cost: used(12_500_000, Some(25_000_000)),
            tokens: used(1_200_000, Some(2_000_000)),
            cached: 0,
        }),
        all: Both {
            cost: used(12_500_000, Some(25_000_000)),
            tokens: used(1_200_000, Some(2_000_000)),
            cached: 0,
        },
        each: Both {
            cost: New {
                cap: None,
                from_config: true,
            },
            tokens: New {
                cap: Some(2_000_000),
                from_config: false,
            },
            cached: 0,
        },
    };
    let screen = limits(&of, Some(u16::try_from(TEXT_WIDTH_80_COL).unwrap()));
    let rendered = text(&screen);
    assert!(rendered.contains("$12.50 of $25.00"), "{rendered}");
    assert!(rendered.contains("1.2M of 2M tokens"), "{rendered}");
    for line in rendered.lines() {
        let width = line.chars().count();
        assert!(
            width <= TEXT_WIDTH_80_COL,
            "line too wide ({width} > {TEXT_WIDTH_80_COL}): {line:?}"
        );
    }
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
