//! What the harness tells an agent about its task. The words are those of
//! the plan the user approved.

use std::fmt::Write as _;

use super::Failure;
use crate::plan::{Contract, Plan, Task};

/// How the agent finishes, after the name and the file of its test.
const HOW_TO_FINISH: &str = "\
You cannot read that test: its file is empty for you, so leave it as it is. If it is not in a \
`tests/` directory, declare it as a `#[cfg(test)]` module where it belongs. When the task is done, \
end your turn. The harness then runs the test and tells you if it fails. Nobody can answer \
questions, so decide by yourself and stay inside your task.";

/// The first message to the agent of `task`, or `None` when the plan does
/// not have it. It has no test's code.
#[must_use]
pub fn brief(plan: &Plan, task: &str) -> Option<String> {
    let task = plan.tasks.iter().find(|t| t.id == task)?;
    let mut text = format!(
        "You are one agent of a team. The goal of the team:\n{}\n\nYour task, `{}`:\n{}\n",
        plan.goal, task.id, task.goal
    );
    let owned = task.owns.iter().map(|item| format!("`{item}`"));
    list(&mut text, "Change only this code, which is yours:", owned);
    list(
        &mut text,
        "Write these exactly so, since other agents already use them:",
        contracts(plan, &task.provides),
    );
    list(
        &mut text,
        "Other agents write these now. Use them as they are here, and don't write them:",
        contracts(plan, &task.needs),
    );
    let conventions = plan.conventions.iter().cloned();
    list(&mut text, "Rules for the whole team:", conventions);
    let judge = &task.test;
    // Writing to a `String` cannot fail.
    let _ = write!(
        text,
        "\nThe test `{}` in `{}` judges your work. {HOW_TO_FINISH}",
        judge.name, judge.file
    );
    Some(text)
}

/// The message to the agent of `task` after its test failed.
#[must_use]
pub fn try_again(task: &Task, failure: &Failure) -> String {
    let at = failure.at.as_ref();
    let at = at.map(|at| format!(" at {at}")).unwrap_or_default();
    format!(
        "The test `{}` failed{at}:\n{}\n\nFix it, then end your turn, and the harness runs the test \
         again.",
        task.test.name, failure.message
    )
}

/// The contracts called `names`, one line each.
fn contracts<'a>(plan: &'a Plan, names: &'a [String]) -> impl Iterator<Item = String> + 'a {
    let wanted = |contract: &&Contract| names.contains(&contract.name);
    let line = |c: &Contract| format!("`{}`: {}", c.item, c.signature);
    plan.contracts.iter().filter(wanted).map(line)
}

/// Adds `title` and a line for each of `items`, unless there are none.
fn list(text: &mut String, title: &str, items: impl Iterator<Item = String>) {
    for (item, at) in items.zip(0..) {
        if at == 0 {
            let _ = write!(text, "\n{title}\n");
        }
        let _ = writeln!(text, "- {item}");
    }
}
