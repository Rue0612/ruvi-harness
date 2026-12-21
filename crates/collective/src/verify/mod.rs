//! Deterministic pre-LLM verification loop (Wave 1.2,
//! `docs/verification-design.md`).
//!
//! The pure part: which steps run, in which order, when the loop stops, and
//! how its report reads. Running git, cargo and the parser is the caller's
//! job ([`StepRunner`]); this module never spawns a process or touches the
//! file system.

pub mod fingerprint;
pub mod status;

use std::fmt::Write as _;

use crate::compact::clean_line;

/// Most detail lines shown under one step before a count of the rest.
pub const MAX_STEP_LINES: usize = 20;
/// Indent of a step's detail lines.
const DETAIL_INDENT: &str = "  ";
/// First line of a report served from the cache.
const CACHED_MARK: &str = " (cached)";

/// One step of the loop, in the order it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// List the changed paths (`git status`).
    Changes,
    /// Parse every changed Rust file.
    Syntax,
    /// `cargo fmt --check`.
    Format,
    /// `cargo check`.
    Check,
}

impl Step {
    /// The name the report shows.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Changes => "changes",
            Self::Syntax => "syntax",
            Self::Format => "format",
            Self::Check => "check",
        }
    }

    /// Whether a failure of this step skips the steps after it.
    const fn stops_loop(self) -> bool {
        matches!(self, Self::Changes | Self::Syntax)
    }
}

/// How one step ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepStatus {
    /// The step ran and found nothing wrong.
    Passed,
    /// The step ran and found problems.
    Failed,
    /// The step could not run (tool missing, quota, sandbox).
    Unavailable,
    /// The step did not run because of `why`.
    Skipped(SkipReason),
}

/// Why a step did not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// An earlier step that stops the loop failed.
    EarlierFailed(Step),
    /// Plan mode never builds.
    PlanMode,
    /// No changed path is a Rust file.
    NoRustChanges,
}

/// One step's outcome and what the agent should read about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepResult {
    /// Which step.
    pub step: Step,
    /// How it ended.
    pub status: StepStatus,
    /// One summary after the step name (may be empty).
    pub summary: String,
    /// Detail lines (failures), untrusted text cleaned on render.
    pub details: Vec<String>,
}

impl StepResult {
    /// A result with no detail lines.
    #[must_use]
    pub fn new(step: Step, status: StepStatus, summary: impl Into<String>) -> Self {
        Self {
            step,
            status,
            summary: summary.into(),
            details: Vec::new(),
        }
    }

    /// The same result with `details`.
    #[must_use]
    pub fn with_details(mut self, details: Vec<String>) -> Self {
        self.details = details;
        self
    }
}

/// Runs the steps the loop asks for. Each call returns that step's result;
/// the loop decides what runs next.
pub trait StepRunner {
    /// Lists the changed paths. Its result also tells whether any changed
    /// path is a Rust file ([`ChangesOutcome::has_rust`]).
    fn changes(&mut self) -> ChangesOutcome;
    /// Parses every changed Rust file.
    fn syntax(&mut self) -> StepResult;
    /// Runs the formatter check.
    fn format(&mut self) -> StepResult;
    /// Runs the type check.
    fn check(&mut self) -> StepResult;
}

/// The result of [`StepRunner::changes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangesOutcome {
    /// The step's result.
    pub result: StepResult,
    /// At least one changed path is a Rust file.
    pub has_rust: bool,
}

/// The whole loop's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyReport {
    /// One result per [`Step`], in order.
    pub steps: Vec<StepResult>,
}

/// Runs the loop: changes, syntax, format, check. A failed `changes` or
/// `syntax` skips everything after it; a failed `format` does not, since
/// formatting never hides a type error. `plan_mode` skips `check`.
pub fn run_loop(runner: &mut dyn StepRunner, plan_mode: bool) -> VerifyReport {
    let changes = runner.changes();
    let mut steps = vec![changes.result];
    for step in [Step::Syntax, Step::Format, Step::Check] {
        let stopper = steps
            .iter()
            .find(|done| done.step.stops_loop() && done.status == StepStatus::Failed)
            .map(|done| done.step);
        let skip = if let Some(failed) = stopper {
            Some(SkipReason::EarlierFailed(failed))
        } else if step == Step::Syntax && !changes.has_rust {
            Some(SkipReason::NoRustChanges)
        } else if step == Step::Check && plan_mode {
            Some(SkipReason::PlanMode)
        } else {
            None
        };
        steps.push(match skip {
            Some(why) => StepResult::new(step, StepStatus::Skipped(why), ""),
            None => match step {
                Step::Syntax => runner.syntax(),
                Step::Format => runner.format(),
                _ => runner.check(),
            },
        });
    }
    VerifyReport { steps }
}

impl VerifyReport {
    /// Whether no step failed or was unavailable (skips are fine).
    #[must_use]
    pub fn passed(&self) -> bool {
        self.steps
            .iter()
            .all(|step| matches!(step.status, StepStatus::Passed | StepStatus::Skipped(_)))
    }

    /// Whether every step ran or was skipped by the loop's own rules: no
    /// step was unavailable. Only a complete report is worth caching.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.steps
            .iter()
            .all(|step| step.status != StepStatus::Unavailable)
    }

    /// The compact text the agent reads; `cached` marks a report served
    /// again without running anything.
    #[must_use]
    pub fn render(&self, cached: bool) -> String {
        let mut out = String::from("verify: ");
        out.push_str(&self.verdict());
        if cached {
            out.push_str(CACHED_MARK);
        }
        for step in &self.steps {
            out.push('\n');
            render_step(&mut out, step);
        }
        out
    }

    fn verdict(&self) -> String {
        let first_bad = self
            .steps
            .iter()
            .find(|step| matches!(step.status, StepStatus::Failed | StepStatus::Unavailable));
        match first_bad {
            None => "passed".to_owned(),
            Some(step) if step.status == StepStatus::Failed => {
                format!("failed at {}", step.step.name())
            }
            Some(step) => format!("incomplete ({} unavailable)", step.step.name()),
        }
    }
}

fn render_step(out: &mut String, step: &StepResult) {
    let status = match &step.status {
        StepStatus::Passed => "passed".to_owned(),
        StepStatus::Failed => "failed".to_owned(),
        StepStatus::Unavailable => "unavailable".to_owned(),
        StepStatus::Skipped(why) => format!("skipped ({})", skip_text(*why)),
    };
    let _ = write!(out, "{}: {status}", step.step.name());
    if !step.summary.is_empty() {
        let _ = write!(out, ", {}", clean_line(&step.summary));
    }
    for line in step.details.iter().take(MAX_STEP_LINES) {
        let _ = write!(out, "\n{DETAIL_INDENT}{}", clean_line(line));
    }
    if step.details.len() > MAX_STEP_LINES {
        let rest = step.details.len() - MAX_STEP_LINES;
        let _ = write!(out, "\n{DETAIL_INDENT}[{rest} more]");
    }
}

fn skip_text(why: SkipReason) -> String {
    match why {
        SkipReason::EarlierFailed(step) => format!("{} failed", step.name()),
        SkipReason::PlanMode => "Plan mode does not build".to_owned(),
        SkipReason::NoRustChanges => "no changed Rust file".to_owned(),
    }
}

#[cfg(test)]
#[path = "verify_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "status_tests.rs"]
mod status_tests;

#[cfg(test)]
#[path = "fingerprint_tests.rs"]
mod fingerprint_tests;
