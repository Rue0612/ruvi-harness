//! What a card says about other goals: which work fails with its own
//! (harness decision `0048`), and who goes first (`0040`).

use serde_json::Value;

use crate::agents_map_cards::{DEFAULT, MUTED, WARN, span};
use crate::team_list::Task;
use crate::team_map_cards::labelled;

/// `Fails with: ` and the name of the goal, once for each goal. Nothing when
/// none of `tasks` fails with another goal's.
pub fn clash_line<'a>(tasks: impl IntoIterator<Item = &'a Task>) -> Option<Vec<Value>> {
    let clashes: Vec<_> = tasks.into_iter().flat_map(|task| &task.clashes).collect();
    let first = clashes.first()?;
    let mut others: Vec<&str> = clashes.iter().map(|clash| clash.goal.as_str()).collect();
    others.sort_unstable();
    others.dedup();
    let label = if first.why == SAME_CODE {
        "Same code as: "
    } else {
        "Fails with: "
    };
    Some(labelled(label, &and_more(&first.name, others.len()), WARN))
}

/// What a task in line says: the goal whose turn it is, unless it only waits
/// for a free agent.
pub fn turn_line(task: &Task) -> Vec<Value> {
    match task.waits_for.first() {
        Some(first) => labelled(
            "Waits for: ",
            &and_more(&first.name, task.waits_for.len()),
            DEFAULT,
        ),
        None => vec![span("Next in line", MUTED)],
    }
}

/// `name`, and how many more there are of `all`.
fn and_more(name: &str, all: usize) -> String {
    match all {
        ..=1 => name.to_owned(),
        _ => format!("{name} +{}", all - 1),
    }
}

/// Why two works don't even join.
const SAME_CODE: &str = "same_code";
