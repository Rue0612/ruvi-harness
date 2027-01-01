//! What the cards of a plan that waits for the user say and can do (harness
//! decisions `0038` and `0045`).

use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use crate::agents_map_cards::{DEFAULT, MUTED, OK, WARN, count, span};
use crate::team_list::{Draft, Goal, Gone, Task};
use crate::team_map_cards::{action, labelled};

/// What the cards send for each thing they can do.
pub const PLAN: &str = "plan";
pub const START: &str = "start";
pub const REFUSE: &str = "refuse";
pub const ASK: &str = "ask";
pub const EDIT: &str = "edit";
pub const UNDO: &str = "undo";

/// In the box where the user writes what to change. Ruvi takes 48 characters.
const ASK_HINT: &str = "The agent writes a new draft; nothing starts";

/// The end of `item`, a path or a symbol in one: enough to tell the file.
fn short(item: &str) -> &str {
    const PARTS: usize = 2;
    let cut = item.rmatch_indices('/').nth(PARTS - 1);
    cut.map_or(item, |(at, _)| &item[at + 1..])
}

/// What a task of a plan changes, and what it gives or waits for.
pub fn draft_lines(task: &Task) -> Vec<Vec<Value>> {
    let mut lines = Vec::new();
    if let Some(first) = task.owns.first() {
        let mut line = labelled("Changes: ", short(first), DEFAULT);
        if task.owns.len() > 1 {
            line.push(span(&format!(" +{}", task.owns.len() - 1), MUTED));
        }
        lines.push(line);
    }
    let contracts = [
        ("Gives: ", &task.provides, OK),
        ("Uses: ", &task.needs, OK),
        ("After: ", &task.after, MUTED),
    ];
    let link = contracts
        .into_iter()
        .find(|(_, names, _)| !names.is_empty());
    lines.extend(link.map(|(label, names, style)| labelled(label, &names.join(", "), style)));
    lines
}

/// What the list of a plan's tasks says of one, and its style.
pub const fn draft_word(task: &Task) -> (&'static str, &'static str) {
    if task.read {
        ("✓ read", OK)
    } else if task.changed {
        ("changed", WARN)
    } else {
        ("draft", WARN)
    }
}

/// What the card of a plan says on the board, below the number of tasks.
pub fn draft_goal_lines(goal: &Goal) -> Vec<Vec<Value>> {
    let changed = goal.tasks.iter().filter(|t| t.changed && !t.read).count();
    let read = match goal.unread() {
        0 => span("all read", OK),
        _ if changed > 0 => span(&format!("{changed} changed, not read"), WARN),
        pages => span(&format!("{} not read", count(pages, "page")), WARN),
    };
    vec![vec![read], vec![span("Needs you: your yes", WARN)]]
}

/// What the user can do with a plan, after reading it.
pub fn draft_actions(draft: &Draft, keys: &KeysConfig) -> Vec<Value> {
    let mut ask = action(ASK, "Ask for changes", &keys.ask_plan);
    ask["input"] = json!(true);
    ask["placeholder"] = json!(ASK_HINT);
    let mut actions = vec![
        action(START, "Start the goal", &keys.start_plan),
        action(EDIT, "Edit the plan", &keys.edit_plan),
        ask,
    ];
    if draft.can_undo {
        actions.push(action(UNDO, "Undo the last change", &keys.undo_plan));
    }
    actions.push(action(REFUSE, "Refuse the plan", &keys.refuse_plan));
    actions
}

/// What the last change took away, for the list of the plan's tasks.
pub fn gone_step(gone: &Gone) -> String {
    let where_to = gone.into.as_ref().map_or_else(
        || "Not in the plan any more".to_owned(),
        |into| format!("Now in {into}"),
    );
    format!("gone: {}. {where_to}", gone.id)
}

#[cfg(test)]
#[path = "team_map_drafts_tests.rs"]
mod tests;
