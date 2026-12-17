use super::*;

const EPS: f64 = 1e-9;
const LONG_AGO_DAYS: f64 = 10.0;

fn repeat(o: Outcome, n: usize) -> Vec<Outcome> {
    vec![o; n]
}

#[test]
fn twenty_passes_then_fail_is_about_4_46_bits() {
    // Verifies the spec example: P = 1/22 => log2(22) ≈ 4.459.
    let bits = surprise_bits(&repeat(Outcome::Pass, 20), Outcome::Fail);
    assert!((bits - 4.46).abs() < 0.01, "{bits}");
    assert!(is_promotable(bits));
}

#[test]
fn always_failing_test_is_not_surprising() {
    // Verifies a chronically failing test does not generate promotable notes.
    let bits = surprise_bits(&repeat(Outcome::Fail, 32), Outcome::Fail);
    assert!(bits < 0.1, "{bits}");
    assert!(!is_promotable(bits));
}

#[test]
fn window_ignores_entries_older_than_32() {
    // Verifies a flaky past outside the window does not affect surprise.
    let mut history = repeat(Outcome::Fail, 50);
    history.extend(repeat(Outcome::Pass, SURPRISE_WINDOW));
    let clean = surprise_bits(&repeat(Outcome::Pass, SURPRISE_WINDOW), Outcome::Fail);
    assert!((surprise_bits(&history, Outcome::Fail) - clean).abs() < EPS);
}

#[test]
fn empty_history_is_one_bit() {
    // Verifies the uninformed prior: P = 1/2.
    assert!((surprise_bits(&[], Outcome::Fail) - 1.0).abs() < EPS);
}

#[test]
fn initial_strength_is_clamped() {
    // Verifies bits map linearly into [0, 1] and saturate.
    assert!((initial_strength(4.0) - 0.5).abs() < EPS);
    assert!((initial_strength(100.0) - 1.0).abs() < EPS);
    assert!(initial_strength(-1.0).abs() < EPS);
}

#[test]
fn strength_at_zero_days_equals_v0() {
    // Verifies no decay at t = 0, including negative days treated as 0.
    assert!((strength(0.7, 0.5, 0.0, Layer::Long) - 0.7).abs() < EPS);
    assert!((strength(0.7, 0.5, -3.0, Layer::Short) - 0.7).abs() < EPS);
}

#[test]
fn long_layer_decays_slower_than_short() {
    // Verifies beta < 1 (long) retains more than beta > 1 (short) after t > 1.
    let long = strength(1.0, 0.5, LONG_AGO_DAYS, Layer::Long);
    let short = strength(1.0, 0.5, LONG_AGO_DAYS, Layer::Short);
    assert!(long > short);
}

#[test]
fn higher_importance_decays_slower() {
    // Verifies importance lowers lambda.
    let low = strength(1.0, 0.1, LONG_AGO_DAYS, Layer::Long);
    let high = strength(1.0, 0.9, LONG_AGO_DAYS, Layer::Long);
    assert!(high > low);
}

#[test]
fn importance_is_clamped() {
    // Verifies out-of-range importance behaves like the nearest bound.
    let a = strength(1.0, 5.0, LONG_AGO_DAYS, Layer::Long);
    let b = strength(1.0, 1.0, LONG_AGO_DAYS, Layer::Long);
    assert!((a - b).abs() < EPS);
}

#[test]
fn reinforce_moves_toward_one_and_never_exceeds_it() {
    // Verifies monotone approach to 1 with no overshoot.
    let mut v = 0.2;
    for _ in 0..200 {
        let next = reinforce(v);
        assert!(next > v - EPS && next <= 1.0);
        v = next;
    }
    assert!((reinforce(1.0) - 1.0).abs() < EPS);
}

#[test]
fn prune_threshold_is_exclusive_at_epsilon() {
    // Verifies prune iff strictly below PRUNE_EPSILON.
    assert!(should_prune(PRUNE_EPSILON - 0.001));
    assert!(!should_prune(PRUNE_EPSILON));
}
