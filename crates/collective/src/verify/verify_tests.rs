//! Order and stop rules of the loop, and how its report reads.

use super::{
    ChangesOutcome, SkipReason, Step, StepResult, StepRunner, StepStatus, VerifyReport, run_loop,
};

/// A runner that answers each step with a fixed status and records calls.
struct Fixed {
    changes: StepStatus,
    has_rust: bool,
    syntax: StepStatus,
    format: StepStatus,
    check: StepStatus,
    calls: Vec<Step>,
}

impl Fixed {
    fn passing() -> Self {
        Self {
            changes: StepStatus::Passed,
            has_rust: true,
            syntax: StepStatus::Passed,
            format: StepStatus::Passed,
            check: StepStatus::Passed,
            calls: Vec::new(),
        }
    }

    fn answer(&mut self, step: Step, status: StepStatus) -> StepResult {
        self.calls.push(step);
        StepResult::new(step, status, "")
    }
}

impl StepRunner for Fixed {
    fn changes(&mut self) -> ChangesOutcome {
        ChangesOutcome {
            result: self.answer(Step::Changes, self.changes.clone()),
            has_rust: self.has_rust,
        }
    }
    fn syntax(&mut self) -> StepResult {
        self.answer(Step::Syntax, self.syntax.clone())
    }
    fn format(&mut self) -> StepResult {
        self.answer(Step::Format, self.format.clone())
    }
    fn check(&mut self) -> StepResult {
        self.answer(Step::Check, self.check.clone())
    }
}

fn statuses(report: &VerifyReport) -> Vec<StepStatus> {
    report
        .steps
        .iter()
        .map(|step| step.status.clone())
        .collect()
}

/// Every step runs, in order, when nothing fails.
#[test]
fn runs_every_step_in_order() {
    let mut runner = Fixed::passing();
    let report = run_loop(&mut runner, false);
    assert_eq!(
        runner.calls,
        [Step::Changes, Step::Syntax, Step::Format, Step::Check]
    );
    assert!(report.passed());
    assert!(report.render(false).starts_with("verify: passed\n"));
}

/// A syntax failure stops the loop: cargo would only repeat it, slower.
#[test]
fn syntax_failure_skips_format_and_check() {
    let mut runner = Fixed {
        syntax: StepStatus::Failed,
        ..Fixed::passing()
    };
    let report = run_loop(&mut runner, false);
    assert_eq!(runner.calls, [Step::Changes, Step::Syntax]);
    let skipped = StepStatus::Skipped(SkipReason::EarlierFailed(Step::Syntax));
    assert_eq!(statuses(&report)[2..], [skipped.clone(), skipped]);
    assert!(report.render(false).starts_with("verify: failed at syntax"));
}

/// A format failure does not hide a type error, so check still runs.
#[test]
fn format_failure_still_checks() {
    let mut runner = Fixed {
        format: StepStatus::Failed,
        ..Fixed::passing()
    };
    let report = run_loop(&mut runner, false);
    assert_eq!(runner.calls.last(), Some(&Step::Check));
    assert!(!report.passed());
}

/// Plan mode never builds: check is skipped, the rest runs.
#[test]
fn plan_mode_skips_check() {
    let mut runner = Fixed::passing();
    let report = run_loop(&mut runner, true);
    assert_eq!(runner.calls, [Step::Changes, Step::Syntax, Step::Format]);
    assert_eq!(
        report.steps[3].status,
        StepStatus::Skipped(SkipReason::PlanMode)
    );
    assert!(report.passed());
}

/// Without a changed Rust file there is nothing to parse, but cargo still
/// runs (a changed manifest can break the build).
#[test]
fn no_rust_change_skips_only_syntax() {
    let mut runner = Fixed {
        has_rust: false,
        ..Fixed::passing()
    };
    run_loop(&mut runner, false);
    assert_eq!(runner.calls, [Step::Changes, Step::Format, Step::Check]);
}

/// A step that could not run makes the report incomplete, not failed.
#[test]
fn unavailable_step_is_reported() {
    let mut runner = Fixed {
        check: StepStatus::Unavailable,
        ..Fixed::passing()
    };
    let report = run_loop(&mut runner, false);
    assert!(!report.passed());
    assert!(
        report
            .render(false)
            .starts_with("verify: incomplete (check unavailable)")
    );
}

/// Detail lines are cleaned, capped, and a cached report says so.
#[test]
fn render_cleans_caps_and_marks_cache() {
    let details: Vec<String> = (0..=super::MAX_STEP_LINES)
        .map(|n| format!("src/f{n}.rs: does not parse\u{1b}"))
        .collect();
    let report = VerifyReport {
        steps: vec![
            StepResult::new(Step::Syntax, StepStatus::Failed, "21 files").with_details(details),
        ],
    };
    let text = report.render(true);
    assert!(text.starts_with("verify: failed at syntax (cached)\nsyntax: failed, 21 files\n"));
    assert!(!text.contains('\u{1b}'));
    assert!(text.ends_with("\n  [1 more]"));
}
