//! The keys of the whole map, which check the change (decision 0109).

use serde_json::{Value, json};

/// Id of the map's action that runs mutation testing, as `ui/flow/action`
/// names it.
pub const MUTATE_ACTION_ID: &str = "mutate";
/// What the bar under the map says that it does.
pub const MUTATE_HINT: &str = "test the tests";
/// Its key.
const MUTATE_KEY: &str = "t";

/// Id of the map's action that has another AI look for problems.
pub const FIND_ACTION_ID: &str = "find";
/// What the bar under the map says that it does.
pub const FIND_HINT: &str = "find problems";
/// Its key.
const FIND_KEY: &str = "f";

/// The keys of the whole map: looking for problems with another AI, and, with
/// a changed function to break, mutation testing (`docs/reviewer-design.md`).
pub(super) fn actions(mutable: bool) -> Vec<Value> {
    let test = json!({
        "id": MUTATE_ACTION_ID,
        "label": "Test the tests",
        "hint": MUTATE_HINT,
        "key": MUTATE_KEY,
    });
    let find = json!({
        "id": FIND_ACTION_ID,
        "label": "Find problems with another AI",
        "hint": FIND_HINT,
        "key": FIND_KEY,
    });
    mutable.then_some(test).into_iter().chain([find]).collect()
}
