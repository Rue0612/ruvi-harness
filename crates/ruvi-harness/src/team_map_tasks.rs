//! What the card of a task on the team map says and can do: its agent's, also
//! before there is one.

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use crate::agents_map_cards::{
    DEFAULT, INFO, MUTED, OK, OPEN, OnMap, WARN, agent_actions, count, doing, span,
};
use crate::team_asks::asked;
use crate::team_list::{Goal, GoalState, Task, TaskState};
use crate::team_map_cards::{
    ACCEPT, Card, DECIDE, GO_ON_AGENT, PAUSE_AGENT, REPLACE, RETRY, RISK, STOP_AGENT, action,
    goal_actions, labelled, tokens,
};
use crate::team_map_clashes::{clash_line, turn_line};
use crate::team_map_drafts::{EDIT, PLAN, draft_lines, draft_word, gone_step};

/// Longest heading in the list of actions, in characters.
const MAX_SECTION: usize = 48;
/// The name of a card whose agent does not exist yet.
const NONE_YET: &str = "none yet";
/// What a task of a paused goal waits for.
const WITH_THE_GOAL: &str = "Goes on with the goal";
/// What the card of an agent that the user paused says.
const BY_THE_USER: &str = "You paused it";
const PAUSES: &str = "Pauses when its turn ends";

/// The word at the right end of a task's card, and its style.
const fn task_word(state: TaskState) -> (&'static str, &'static str) {
    match state {
        TaskState::Draft => ("draft", WARN),
        TaskState::Waiting => ("waiting", MUTED),
        TaskState::Next => ("next", MUTED),
        TaskState::Paused => ("paused", MUTED),
        TaskState::Working => ("working", INFO),
        TaskState::Joining => ("testing", INFO),
        TaskState::NeedsYes | TaskState::NeedsReview => ("waiting", WARN),
        TaskState::Stuck => ("stuck", RISK),
        TaskState::Done => ("done", OK),
        TaskState::LeftOut => ("left out", MUTED),
        // A state of a newer daemon is no reason to show nothing.
        TaskState::Other => ("busy", MUTED),
    }
}

/// Whether the agent of `task` was at work and is closed until its paused goal
/// goes on, as after the harness started again.
fn is_held(goal: &Goal, task: &Task, agent: Option<&OnMap>) -> bool {
    task.state == TaskState::Working && goal.state == GoalState::Paused && agent.is_none()
}

/// Whether `agent` runs a turn, which ends before a pause begins.
fn is_in_turn(agent: Option<&OnMap>) -> bool {
    agent.is_some_and(OnMap::is_in_turn)
}

fn why_stuck(task: &Task) -> String {
    if task.is_stopped() {
        "You stopped its agent".to_owned()
    } else {
        format!("{} gave up", count(task.closed().len(), "agent"))
    }
}

fn word_of(goal: &Goal, task: &Task, agent: Option<&OnMap>) -> (&'static str, &'static str) {
    match task.state {
        TaskState::Draft => draft_word(task),
        _ if is_held(goal, task, agent) => task_word(TaskState::Paused),
        TaskState::Working if task.paused && !is_in_turn(agent) => task_word(TaskState::Paused),
        state => task_word(state),
    }
}

/// What a task does or waits for. `agent` is its agent, when that runs, and
/// `owed` what this Ruvi has open from it.
fn task_lines(
    goal: &Goal,
    task: &Task,
    agent: Option<&OnMap>,
    owed: Option<&str>,
) -> Vec<Vec<Value>> {
    let one = |text: &str, style| vec![vec![span(text, style)]];
    let mut lines = match task.state {
        TaskState::Working | TaskState::Paused if task.paused => one(
            if is_in_turn(agent) {
                PAUSES
            } else {
                BY_THE_USER
            },
            MUTED,
        ),
        TaskState::Draft => draft_lines(task),
        TaskState::Working if is_held(goal, task, agent) => one(WITH_THE_GOAL, MUTED),
        TaskState::Working => {
            vec![vec![agent.map_or_else(|| span("Starting", MUTED), doing)]]
        }
        TaskState::Joining => one("Tested with the others next", MUTED),
        TaskState::NeedsYes => one(&format!("Needs you: {}", asked(task.asks())), WARN),
        TaskState::NeedsReview => {
            let owed = owed.unwrap_or("review its work");
            one(&format!("Needs you: {owed}"), WARN)
        }
        TaskState::Stuck => vec![
            vec![span(&why_stuck(task), MUTED)],
            vec![span("Needs you: decide", WARN)],
        ],
        TaskState::Done => one("You accepted it", MUTED),
        TaskState::LeftOut => one("The goal goes on without it", MUTED),
        TaskState::Waiting => {
            let done = |id: &String| {
                let before = goal.tasks.iter().find(|t| t.id == *id);
                before.is_none_or(|t| t.state == TaskState::Done)
            };
            let left: Vec<&str> = task
                .after
                .iter()
                .filter(|id| !done(id))
                .map(String::as_str)
                .collect();
            vec![labelled("After: ", &left.join(", "), MUTED)]
        }
        TaskState::Next => vec![turn_line(task)],
        TaskState::Paused => one(WITH_THE_GOAL, MUTED),
        TaskState::Other => Vec::new(),
    };
    lines.extend(clash_line([task]));
    if let Some(spent) = task.tokens.filter(|spent| *spent > 0) {
        lines.push(vec![span(&format!("{} tokens", tokens(spent)), MUTED)]);
    }
    lines
}

/// The agent of a task, also before there is one.
pub fn task_card(
    goal: &Goal,
    task: &Task,
    agent: Option<&OnMap>,
    owed: Option<&str>,
    keys: &KeysConfig,
) -> Card {
    let (word, style) = word_of(goal, task, agent);
    let last = task.closed().last().map(|closed| closed.agent.as_str());
    let name = task.agent.as_deref().or(last).unwrap_or(NONE_YET);
    let mut lines = vec![labelled("Task: ", &task.id, DEFAULT)];
    lines.extend(task_lines(goal, task, agent, owed));
    let mut actions = task_actions(task, keys);
    actions.extend(agent.into_iter().flat_map(|a| agent_actions(a, keys)));
    let section = cut_chars(&format!("The goal: {}", goal.name), MAX_SECTION);
    actions.extend(goal_actions(goal, keys).into_iter().map(|mut action| {
        action["section"] = json!(section);
        action
    }));
    Card {
        title: name.to_owned(),
        label: "AGENT",
        border: "none",
        style,
        status: Some(span(word, style)),
        waits: task.needs_user(),
        lines,
        actions,
    }
}

fn task_actions(task: &Task, keys: &KeysConfig) -> Vec<Value> {
    let mut actions = Vec::new();
    if task.state == TaskState::Stuck {
        actions.push(action(DECIDE, "Decide what to do", ""));
        actions.push(action(RETRY, "Try with a new agent", &keys.retry_task));
        actions.push(action(EDIT, "Change the task in the plan", &keys.edit_plan));
    }
    if task.agent.is_some() {
        let label = match task.state {
            TaskState::NeedsReview => "Review its work",
            TaskState::NeedsYes => "Answer in its chat",
            _ => "Open the chat",
        };
        actions.push(action(OPEN, label, ""));
    }
    if task.state == TaskState::NeedsReview {
        actions.push(action(ACCEPT, "Mark it as done", &keys.accept_task));
    }
    actions.push(action(PLAN, "Read its page of the plan", ""));
    actions.extend(steer_actions(task, keys));
    actions
}

/// What the user can do with the agent of `task` alone, while it has
/// something left to do.
fn steer_actions(task: &Task, keys: &KeysConfig) -> Vec<Value> {
    let at_work = task.agent.is_some()
        && matches!(
            task.state,
            TaskState::Working
                | TaskState::Joining
                | TaskState::NeedsYes
                | TaskState::Next
                | TaskState::Paused
        );
    let mut actions = Vec::new();
    if task.paused {
        actions.push(action(GO_ON_AGENT, "Go on", &keys.pause_agent));
    } else if at_work {
        actions.push(action(PAUSE_AGENT, "Pause", &keys.pause_agent));
    }
    if at_work {
        actions.push(action(STOP_AGENT, "Stop", &keys.stop_agent));
        actions.push(action(
            REPLACE,
            "Give the task to a new agent",
            &keys.retry_task,
        ));
    }
    actions
}

/// What each task of `goal` does, one in a line. `who` has the agent of a
/// task and what this Ruvi has open from it.
pub fn steps<'a>(
    goal: &Goal,
    who: impl Fn(&Task) -> (Option<&'a OnMap>, Option<&'a str>),
) -> String {
    let mut said = vec![goal.name.clone()];
    said.extend(goal.tasks.iter().map(|task| {
        let (agent, owed) = who(task);
        let (word, _) = word_of(goal, task, agent);
        let first = task_lines(goal, task, agent, owed).into_iter().next();
        let first: String = first
            .iter()
            .flatten()
            .filter_map(|run| run["text"].as_str())
            .collect();
        format!("{word}: {}. {first}", task.id)
    }));
    let gone = goal.draft.iter().flat_map(|draft| &draft.gone);
    said.extend(gone.filter(|_| goal.unread() > 0).map(gone_step));
    said.join("\n")
}
