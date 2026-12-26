//! The ids of new agents. Picking one and making its branch is one step:
//! two agents that start at once would pick the same.

use std::sync::{Mutex, MutexGuard, PoisonError};

static CLAIM: Mutex<()> = Mutex::new(());

/// Held from the pick of an id until its branch exists.
pub(super) fn claim() -> MutexGuard<'static, ()> {
    // It guards no data, so a panic elsewhere left nothing half done.
    CLAIM.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Picks the id of a new worktree for `agent`: `<agent>-<n>` with the smallest
/// `n >= 1` not in `taken`.
#[must_use]
#[expect(
    clippy::maybe_infinite_iter,
    reason = "`taken` is finite, so a free id is found"
)]
pub fn next_id(agent: &str, taken: &[String]) -> String {
    (1..)
        .map(|n| format!("{agent}-{n}"))
        .find(|id| !taken.iter().any(|t| t == id))
        .unwrap_or_default()
}
