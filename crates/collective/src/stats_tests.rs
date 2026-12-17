use super::*;

fn usage(
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    source: TokenSource,
) -> TurnUsage {
    TurnUsage {
        input,
        cache_read,
        cache_write,
        output,
        source,
    }
}

/// Verifies the weighted formula on exact numbers: guards the primary benchmark metric.
#[test]
fn cost_weighted_math_anthropic_5m() {
    let u = usage(1000, 10_000, 800, 50, TokenSource::Proxy);
    // 1000 + 0.1 * 10_000 + 1.25 * 800 = 3000
    assert!((cost_weighted_input(&u, ANTHROPIC_5M) - 3000.0).abs() < 1e-9);
}

/// Verifies totals sum per field across turns, so reports match the raw turns.
#[test]
fn aggregates_several_turns() {
    let mut s = TaskStats::default();
    s.record_turn(usage(10, 100, 20, 5, TokenSource::Proxy));
    s.record_turn(usage(30, 200, 40, 7, TokenSource::Driver));
    assert_eq!(
        (s.input(), s.cache_read(), s.cache_write(), s.output()),
        (40, 300, 60, 12)
    );
    // 40 + 30 + 75 = 145
    assert!((s.cost_weighted_input(ANTHROPIC_5M) - 145.0).abs() < 1e-9);
    assert!(!s.has_unknown());
}

/// Verifies unknown turns are surfaced, not silently counted as zero tokens.
#[test]
fn unknown_turns_are_counted_separately() {
    let mut s = TaskStats::default();
    s.record_turn(usage(10, 0, 0, 1, TokenSource::Proxy));
    s.record_turn(usage(999, 999, 999, 999, TokenSource::Unknown));
    assert_eq!(s.unknown_turns(), 1);
    assert!(s.has_unknown());
    assert_eq!(s.input(), 10);
}

/// Verifies wasted calls aggregate by count and tokens.
#[test]
fn wasted_calls_aggregate() {
    let mut s = TaskStats::default();
    for (reason, tokens) in [
        (WastedReason::Denied, 5),
        (WastedReason::Failed, 7),
        (WastedReason::Repeated, 11),
    ] {
        s.record_wasted(WastedCall {
            tool: "read".into(),
            reason,
            tokens,
        });
    }
    assert_eq!((s.wasted_calls(), s.wasted_tokens()), (3, 23));
}

/// Verifies sums saturate instead of overflowing (panic in debug, wrap in release).
#[test]
fn adds_saturate_at_u64_max() {
    let mut s = TaskStats::default();
    s.record_turn(usage(u64::MAX, 0, 0, 0, TokenSource::Proxy));
    s.record_turn(usage(1, 0, 0, 0, TokenSource::Proxy));
    assert_eq!(s.input(), u64::MAX);
}

/// Verifies the on-disk JSON shape is stable (exact string, `snake_case` source).
#[test]
fn turn_usage_json_shape() {
    let json = serde_json::to_string(&usage(1, 2, 3, 4, TokenSource::Unknown)).unwrap();
    assert_eq!(
        json,
        r#"{"input":1,"cache_read":2,"cache_write":3,"output":4,"source":"unknown"}"#
    );
}

/// Verifies unknown fields are rejected, so format drift fails loudly.
#[test]
fn unknown_field_rejected() {
    let json = r#"{"input":1,"cache_read":2,"cache_write":3,"output":4,"source":"proxy","x":1}"#;
    assert!(serde_json::from_str::<TurnUsage>(json).is_err());
}
