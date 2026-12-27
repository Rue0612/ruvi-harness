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
        }),
        all: Both {
            cost: used(12_500_000, Some(25_000_000)),
            tokens: used(1_200_000, Some(2_000_000)),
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
        },
    };
    let screen = limits(&of);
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
        }),
        ..Limits::default()
    };
    let top = limits(&of);
    assert!(text(&top).contains("$0.81 of $1.00"), "{}", text(&top));
    assert!(text(&top).contains("3.2k tokens, no limit"));
    assert_eq!(top.rows[0], Row::Open(Whose::Agent));

    let unlimited = Row::Pick(Figure::Cost, None);
    assert!(pick(&of, Whose::Agent).rows.contains(&unlimited));
    assert!(!pick(&of, Whose::All).rows.contains(&unlimited));
}
