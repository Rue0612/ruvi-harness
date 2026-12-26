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
        }),
        ..Limits::default()
    };
    let top = limits(&of);
    assert!(text(&top).contains("$0.81 of $1.00"), "{}", text(&top));
    assert!(text(&top).contains("3.2k tokens used, no limit"));
    assert_eq!(top.rows[0], Row::Open(Whose::Agent));

    let unlimited = Row::Pick(Figure::Cost, None);
    assert!(pick(&of, Whose::Agent).rows.contains(&unlimited));
    assert!(!pick(&of, Whose::All).rows.contains(&unlimited));
}
