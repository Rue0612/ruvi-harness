//! What a mutation run says in the review map.

use std::fmt::Write as _;

use serde::Serialize;

use super::Target;
use super::run::{Outcome, Report};
use crate::walkthrough::symbol_node_id;

/// What one function's node gains.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionResult {
    /// The walkthrough node of the function.
    pub node: String,
    /// Its name, for a map that collapsed the node.
    pub name: String,
    /// A sentence for its body.
    pub sentence: String,
    /// No test notices it broken.
    pub risk: bool,
    /// A test fails when it is broken.
    pub caught: bool,
}

/// `review/mutants`' answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Answer {
    /// One entry per tested function.
    pub results: Vec<FunctionResult>,
    /// The whole run in a few sentences.
    pub summary: String,
    /// Commands that could not start or were refused.
    pub errors: Vec<String>,
}

/// The sentences of `report`, a run over `targets` with room for `limit`
/// functions.
#[must_use]
pub fn answer(report: Report, targets: &[Target], limit: usize) -> Answer {
    let results: Vec<FunctionResult> = report
        .results
        .iter()
        .filter_map(|&(i, outcome)| {
            let key = &targets.get(i)?.key;
            let sentence = match outcome {
                Outcome::Caught => "Broken on purpose, a test fails.".to_owned(),
                Outcome::Survived(stub) => format!(
                    "No test notices: every one passes with the body replaced by `{}`.",
                    stub.expression()
                ),
                Outcome::NotBuilt => "No broken body builds, so it isn't counted.".to_owned(),
                Outcome::Unfinished => "A run of its broken body did not finish.".to_owned(),
            };
            Some(FunctionResult {
                node: symbol_node_id(key),
                name: key.qualname.clone(),
                sentence,
                risk: matches!(outcome, Outcome::Survived(_)),
                caught: outcome == Outcome::Caught,
            })
        })
        .collect();
    let count =
        |wanted: fn(&Outcome) -> bool| report.results.iter().filter(|(_, o)| wanted(o)).count();
    let survived: Vec<&str> = results
        .iter()
        .filter(|r| r.risk)
        .map(|r| r.name.as_str())
        .collect();
    let mut summary = format!(
        "Broke {} changed functions: {} caught by a test, {} that no test notices.",
        results.len(),
        count(|o| *o == Outcome::Caught),
        survived.len()
    );
    if !survived.is_empty() {
        let _ = write!(summary, " No test notices {}.", survived.join(", "));
    }
    let skipped = [
        (
            count(|o| *o == Outcome::NotBuilt),
            "not counted, nothing built",
        ),
        (count(|o| *o == Outcome::Unfinished), "unfinished"),
        (report.no_passing_test, "without a passing test"),
    ];
    for (n, what) in skipped {
        if n > 0 {
            let _ = write!(summary, " {n} {what}.");
        }
    }
    if report.left_out > 0 {
        let _ = write!(
            summary,
            " {} left out by the limit of {limit} (max_mutated_functions).",
            report.left_out
        );
    }
    Answer {
        results,
        summary,
        errors: report.errors,
    }
}
