//! What a card says when its work passes alone and fails with that of
//! another goal (harness decision `0048`).

use serde_json::Value;

use crate::agents_map_cards::WARN;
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
    let more = match others.len() {
        1 => String::new(),
        all => format!(" +{}", all - 1),
    };
    let label = if first.why == SAME_CODE {
        "Same code as: "
    } else {
        "Fails with: "
    };
    Some(labelled(label, &format!("{}{more}", first.name), WARN))
}

/// Why two works don't even join.
const SAME_CODE: &str = "same_code";
