//! What the keys do on the line of a plan in the project's chat (harness
//! decision `0139`).

use ruvi_plugin_sdk::protocol::{ChatOpenParams, Level};
use serde_json::Value;

use super::Plugin;
use crate::agents_map::Wish;
use crate::agents_map_cards::OPEN;
use crate::chat::PlanLine;
use crate::team_list::{Goal, GoalState, OnTeam, TaskState};
use crate::team_map_cards::DECIDE;
use crate::team_map_drafts::PLAN;

/// Told on the line of a plan that the user refused, or took off the map.
const GONE: &str = "this plan is not on the map any more";

/// What of `goal` waits for the user, and what they do about it. A stuck task
/// comes first: the chat speaks of it.
fn first_need(goal: &Goal) -> Option<(OnTeam, &'static str)> {
    if goal.state == GoalState::Draft {
        return Some((OnTeam::of(goal, None), PLAN));
    }
    let mut needs: Vec<_> = goal.tasks.iter().filter(|t| t.needs_user()).collect();
    needs.sort_by_key(|task| task.state != TaskState::Stuck);
    let task = *needs.first()?;
    let action = if task.state == TaskState::Stuck {
        DECIDE
    } else {
        OPEN
    };
    Some((OnTeam::of(goal, Some(task)), action))
}

impl Plugin {
    /// Takes a `chat/open`: opens what the block stands for. The line of a
    /// plan opens what waits for the user there, or else its card.
    pub(in crate::plugin) fn chat_open(&self, params: Value) {
        let line = serde_json::from_value(params.clone())
            .ok()
            .and_then(|ChatOpenParams { tab, block, .. }| self.chats.plan_at(tab.0, block));
        let need = match &line {
            None => return self.chats.opened(&self.host, params),
            Some(PlanLine::Of(goal)) => first_need(goal),
            Some(PlanLine::Gone) => None,
        };
        match (need, line) {
            (Some((about, action)), _) => self.team_action(
                about,
                Wish {
                    action: action.to_owned(),
                    text: String::new(),
                },
            ),
            (None, Some(line)) => self.show_plan(line),
            (None, None) => {}
        }
    }

    /// Goes to the card of a plan on the map.
    pub(super) fn show_plan(&self, line: PlanLine) {
        match line {
            PlanLine::Of(goal) => self.show_card(OnTeam::of(&goal, None)),
            PlanLine::Gone => self.tell_user(Level::Info, GONE),
        }
    }
}

#[cfg(test)]
#[path = "plugin_plan_line_tests.rs"]
mod tests;
