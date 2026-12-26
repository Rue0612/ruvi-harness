//! What the harness tells an agent about its task. The words are those of
//! the plan the user approved.

use std::fmt::Write as _;

use super::Failure;
use super::contracts::Side;
use crate::plan::{Contract, Plan, Task};

/// How the agent finishes, after the name and the file of its test.
const HOW_TO_FINISH: &str = "\
You cannot read that test: its file is empty for you, so leave it as it is. If it is not in a \
`tests/` directory, declare it as a `#[cfg(test)]` module where it belongs. When the task is done, \
end your turn. The harness then runs the test and tells you if it fails. The user \
cannot answer questions, so decide by yourself and stay inside your task. If it does not fit with \
that of other agents, use the tool `team_form`.";

/// The first message to the agent of `task`, or `None` when the plan does
/// not have it. It has no test's code.
#[must_use]
pub fn brief(plan: &Plan, task: &str) -> Option<String> {
    let task = plan.tasks.iter().find(|t| t.id == task)?;
    let mut kept = plan.contracts_kept_by(task);
    let mut needs = plan.contracts_called(&task.needs);
    needs.retain(|contract| !kept.contains(contract));
    let provides = plan.contracts_called(&task.provides);
    let mut text = format!(
        "You are one agent of a team. The goal of the team:\n{}\n\nYour task, `{}`:\n{}\n",
        plan.goal, task.id, task.goal
    );
    let owned = task.owns.iter().map(|item| format!("`{item}`"));
    list(&mut text, "Change only this code, which is yours:", owned);
    list(
        &mut text,
        "Write these exactly so, since other agents already use them:",
        provides.into_iter().map(contract_line),
    );
    list(
        &mut text,
        "Other agents write these now. Use them as they are here, and don't write them. A function may be \
         empty in your code, with only a `todo!()`:",
        needs.into_iter().map(contract_line),
    );
    kept.retain(|c| !task.provides.contains(&c.name));
    list(
        &mut text,
        "Keep these exactly so. They are in your code, and other agents use them:",
        kept.into_iter().map(contract_line),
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

/// The message to the agent of `task` after its test passed, but its code
/// does not keep the contracts of the plan.
#[must_use]
pub fn keep_contracts(task: &Task, failure: &Failure) -> String {
    format!(
        "The test `{}` passes, but your code does not keep what was agreed with other agents:\n{}\n\n\
         Fix it, then end your turn, and the harness looks again.",
        task.test.name, failure.message
    )
}

/// The message to the agent of `task` after the test of `tested`, one of the
/// two, failed on the work of both. `side` is that of `task`. A test crosses
/// only as its name, how it failed and where.
pub(super) fn failed_together(
    plan: &Plan,
    task: &str,
    tested: &str,
    side: Side,
    failure: &Failure,
) -> String {
    let find = |id: &str| plan.tasks.iter().find(|t| t.id == id);
    let test = find(tested).map_or("", |t| t.test.name.as_str());
    let needs = find(tested).map(|t| t.needs.as_slice()).unwrap_or_default();
    let mine = |name: &&String| {
        let writes = find(task).is_some_and(|t| t.provides.contains(name));
        side == Side::User || writes
    };
    let names: Vec<String> = needs
        .iter()
        .filter(mine)
        .map(|n| format!("`{n}`"))
        .collect();
    let (names, message) = (names.join(", "), &failure.message);
    let at = failure.at.as_ref();
    let at = at.map(|at| format!(" in `{at}`")).unwrap_or_default();
    match side {
        Side::User => format!(
            "The test `{test}` passes with your work alone. With the work of the agents that write \
             {names}, it fails{at}: {message}. You cannot see their work or more of the error, and \
             they hear this too. Check how you use {names}, fix what is wrong, then end your turn."
        ),
        Side::Owner => format!(
            "Your own test passes. With your work, the test `{test}` of task `{tested}`, which uses \
             {names}, fails{at}: {message}. You cannot see that work or more of the error, and its \
             agent hears this too. Check that {names} does all it should. Fix it, or change nothing \
             if it is right, then end your turn."
        ),
    }
}

fn contract_line(contract: &Contract) -> String {
    format!("`{}`: {}", contract.item, contract.signature)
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
