use super::*;

/// Real `cargo test` stdout of a binary with one passing, one failing and one
/// ignored test (rustc 1.97).
const ONE_FAILURE: &str = "
running 3 tests
test t::skip ... ignored
test t::ok ... ok
test t::bad ... FAILED

failures:

---- t::bad stdout ----

thread 't::bad' (1081) panicked at src/main.rs:8:24:
assertion `left == right` failed: nope
  left: 1
 right: 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    t::bad

test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s
";

/// Verifies the panic location and message survive and everything else
/// (passing lines, backtrace hint, the closing failure list) is dropped.
#[test]
fn keeps_failure_panic_and_totals() {
    let report = compact_test_output(ONE_FAILURE);
    assert_eq!(
        report.render(),
        "tests: FAILED, 1 passed, 1 failed, 1 ignored, 0 filtered out\n\
         FAILED t::bad\n  \
         thread 't::bad' (1081) panicked at src/main.rs:8:24:\n  \
         assertion `left == right` failed: nope\n  \
         \x20 left: 1\n  \
         \x20right: 2"
    );
}

/// Verifies totals add up across binaries (unit, integration, doc tests),
/// since `cargo test` prints one summary per binary.
#[test]
fn sums_totals_across_binaries() {
    let text = "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 2 filtered out; finished in 0.01s\n\
                test result: ok. 4 passed; 0 failed; 0 ignored; 1 measured; 0 filtered out; finished in 0.00s\n";
    let report = compact_test_output(text);
    let totals = report.totals.expect("totals");
    assert_eq!(
        (
            totals.passed,
            totals.ignored,
            totals.measured,
            totals.filtered_out
        ),
        (7, 1, 1, 2)
    );
    assert_eq!(
        report.render(),
        "tests: ok, 7 passed, 0 failed, 1 ignored, 2 filtered out, 1 measured"
    );
}

/// Verifies a `#[should_panic]` failure finds its output section, whose
/// header lacks the suffix of the result line.
#[test]
fn matches_should_panic_sections() {
    let text = "test t::p - should panic ... FAILED\n\nfailures:\n\n---- t::p stdout ----\nnote: test did not panic as expected\n\nfailures:\n    t::p\n\n\
                test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
    let report = compact_test_output(text);
    assert_eq!(report.failures[0].name, "t::p - should panic");
    assert_eq!(
        report.failures[0].output,
        ["note: test did not panic as expected"]
    );
}

/// Verifies doc-test names (with spaces and parentheses) are matched whole.
#[test]
fn handles_doc_test_names() {
    let text = "test src/lib.rs - add (line 3) ... FAILED\n\nfailures:\n\n---- src/lib.rs - add (line 3) stdout ----\nerror[E0425]: cannot find value `y`\n\nfailures:\n";
    let report = compact_test_output(text);
    assert_eq!(
        report.failures[0].output,
        ["error[E0425]: cannot find value `y`"]
    );
}

/// Verifies a run with no summary (build failure or crash) is reported as
/// such, not as a pass.
#[test]
fn reports_missing_summary() {
    let report = compact_test_output("running 1 test\ntest t::boom ... FAILED\n");
    assert_eq!(report.totals, None);
    assert_eq!(
        report.render(),
        "tests: no result, 1 failure seen\nFAILED t::boom"
    );
}

/// Verifies the per-failure line cap and the count of hidden lines.
#[test]
fn caps_failure_output_lines() {
    let body = (0..MAX_FAILURE_OUTPUT_LINES + 2)
        .map(|n| format!("line {n}\n"))
        .collect::<Vec<_>>()
        .concat();
    let text = format!("test a ... FAILED\nfailures:\n---- a stdout ----\n{body}failures:\n");
    let rendered = compact_test_output(&text).render();
    // Status line, test name, the capped output, then the "not shown" line.
    assert_eq!(rendered.lines().count(), 2 + MAX_FAILURE_OUTPUT_LINES + 1);
    assert!(rendered.ends_with("  2 more lines not shown"));
}

/// Verifies the cap on failed tests, so a broken suite stays bounded.
#[test]
fn caps_shown_failures() {
    let text = (0..=MAX_SHOWN_FAILURES)
        .map(|n| format!("test t{n} ... FAILED\n"))
        .collect::<Vec<_>>()
        .concat();
    let rendered = compact_test_output(&text).render();
    assert!(rendered.ends_with("1 more failure not shown"));
    assert_eq!(
        rendered
            .lines()
            .filter(|l| l.starts_with(RESULT_FAILED))
            .count(),
        MAX_SHOWN_FAILURES
    );
}

/// Verifies output printed by a passing test (`--show-output`) is not shown,
/// and a test printing a fake result line inside its output is not counted.
#[test]
fn ignores_success_sections_and_fake_result_lines() {
    let text = "test a ... ok\n\nsuccesses:\n\n---- a stdout ----\ntest fake ... FAILED\n\nsuccesses:\n    a\n\n\
                test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
    let report = compact_test_output(text);
    assert!(report.failures.is_empty());
    assert!(report.render().starts_with("tests: ok, 1 passed"));
}
