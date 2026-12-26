//! What each card of the team map says and can do. Where it goes is in
//! `team_map`.
//!
//! Every word and number comes from the daemon or from what waits for the
//! user in this Ruvi; nothing is guessed.

use std::iter;

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use crate::agents_map_cards::{
    DEFAULT, INFO, MAX_TEXT, MUTED, OK, OPEN, OnMap, SEPARATOR, WARN, agent_actions, count, doing,
    span,
};
use crate::team_asks::asked;
use crate::team_list::{Area, Goal, GoalState, Task, TaskState};
use crate::team_map_clashes::{clash_line, turn_line};
use crate::team_map_drafts::{PLAN, draft_actions, draft_goal_lines, draft_lines, draft_word};

/// Styles of Ruvi's `ui/flow` that only this map uses.
pub const ACCENT: &str = "accent";
const RISK: &str = "risk";

/// What the cards send for each thing they can do.
pub const PAUSE: &str = "pause";
pub const GO_ON: &str = "go_on";
pub const STOP: &str = "stop";
pub const ACCEPT: &str = "accept";
pub const RETRY: &str = "retry";
pub const DECIDE: &str = "decide";
pub const READ: &str = "read";
pub const READ_ALL: &str = "read_all";
pub const ALL_TEAMS: &str = "all_teams";

/// Longest heading in the list of actions, in characters.
const MAX_SECTION: usize = 48;
/// Most agents that a goal's card names.
const NAMES: usize = 2;
/// The name of a card whose agent does not exist yet.
const NONE_YET: &str = "none yet";
/// The shape of a team's card: a folder, with its label on the tab.
pub const FOLDER: &str = "folder";
/// The most lines Ruvi takes in a card.
pub const MAX_LINES: usize = 4;
/// What a task of a paused goal waits for.
const WITH_THE_GOAL: &str = "Goes on with the goal";

/// A card before it has a place.
pub struct Card {
    pub title: String,
    pub label: &'static str,
    pub border: &'static str,
    pub style: &'static str,
    pub status: Option<Value>,
    pub lines: Vec<Vec<Value>>,
    pub actions: Vec<Value>,
}

/// What a card can do. Ruvi takes only a letter or digit as its key.
pub fn action(id: &str, label: &str, key: &str) -> Value {
    let mut chars = key.chars();
    let key = chars.next().filter(|_| chars.next().is_none());
    let key = key.filter(char::is_ascii_alphanumeric);
    json!({ "id": id, "label": label, "key": key })
}

/// `1 needs you`, `2 need you`.
pub fn need_you(number: usize) -> String {
    let verb = if number == 1 { "needs" } else { "need" };
    format!("{number} {verb} you")
}

/// `812`, `31k`, `1.2M`: how many tokens, short.
pub fn tokens(number: u64) -> String {
    const THOUSAND: u64 = 1000;
    const MILLION: u64 = THOUSAND * THOUSAND;
    match number {
        ..THOUSAND => number.to_string(),
        THOUSAND..MILLION => format!("{}k", number / THOUSAND),
        _ => {
            let tenths = number / (MILLION / 10);
            format!("{}.{}M", tenths / 10, tenths % 10)
        }
    }
}

/// `label` in the dim style, then `text`.
pub fn labelled(label: &str, text: &str, style: &str) -> Vec<Value> {
    vec![span(label, MUTED), span(text, style)]
}

/// The project in the middle of its map, or beside this Ruvi's own.
pub fn project_card(name: &str, goals: &[&Goal], agents: usize, needs: usize) -> Card {
    let (done, all) = goals.iter().fold((0, 0), |(done, all), goal| {
        (done + goal.done, all + goal.tasks.len())
    });
    let running = count(agents, "agent");
    let mut lines = vec![vec![span(
        &format!("{}{SEPARATOR}{running}", count(goals.len(), "goal")),
        MUTED,
    )]];
    if all > 0 {
        lines.push(vec![span(&format!("{done} of {all} tasks done"), MUTED)]);
    }
    if needs > 0 {
        lines.push(vec![span(&need_you(needs), WARN)]);
    }
    Card {
        title: name.to_owned(),
        label: "PROJECT",
        border: "double",
        style: INFO,
        status: None,
        lines,
        actions: Vec::new(),
    }
}

/// How many agents work on `goal` in the team `area`, or in all of them.
pub fn working_in(goal: &Goal, area: Option<&str>) -> usize {
    let here = |t: &&Task| area.is_none() || t.area.as_deref() == area;
    goal.working().filter(here).count()
}

/// Which map a team's card is on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum On {
    /// Its own, in the middle.
    Own,
    /// The project's or another team's: its agents are at the right end of
    /// its name.
    Beside,
    /// Where the card is narrow, as beyond a goal: its name has its row.
    Narrow,
}

/// A team with a goal: a folder.
pub fn team_card(area: &Area, goals: &[&Goal], on: On) -> Card {
    let agents: usize = goals.iter().map(|g| working_in(g, Some(&area.id))).sum();
    let needs: usize = goals.iter().map(|goal| goal.needs()).sum();
    let number = count(goals.len(), "goal");
    let mut lines = Vec::new();
    let mut status = None;
    if on == On::Own {
        let agents = count(agents, "agent");
        lines.push(vec![span(&format!("{number}{SEPARATOR}{agents}"), MUTED)]);
        if let Some(path) = area.paths.first() {
            let more = match area.paths.len() {
                1 => String::new(),
                all => format!(" +{}", all - 1),
            };
            lines.push(labelled("Area: ", &format!("{path}{more}"), DEFAULT));
        }
    } else {
        lines.push(vec![span(&number, MUTED)]);
        let agents = (agents > 0).then(|| span(&count(agents, "agent"), MUTED));
        if on == On::Narrow {
            lines.extend(agents.map(|agents| vec![agents]));
        } else {
            status = agents;
        }
    }
    if needs > 0 {
        lines.push(vec![span(&need_you(needs), WARN)]);
    }
    // The room below the last line, as the folder has when it is not full.
    // A narrow card has its blank row above, for a long name.
    if on != On::Narrow && lines.len() < MAX_LINES {
        lines.push(Vec::new());
    }
    Card {
        title: area.name.clone(),
        label: "TEAM",
        border: FOLDER,
        // Ruvi gives a folder of no style the theme's colour for teams.
        style: DEFAULT,
        status,
        lines,
        actions: Vec::new(),
    }
}

/// Where a goal is, in a few words.
fn goal_words(goal: &Goal, area: Option<&str>) -> Value {
    let needs = goal.needs();
    match goal.state {
        GoalState::Draft => span("plan needs you", WARN),
        GoalState::Done => span("● done, not read", OK),
        GoalState::Stopped => span("stopped, not read", MUTED),
        // Said first: nothing goes on until the user says so.
        GoalState::Paused if needs > 0 => {
            span(&format!("paused{SEPARATOR}{}", need_you(needs)), WARN)
        }
        _ if needs > 0 => span(&need_you(needs), WARN),
        GoalState::Paused => {
            let why = goal.paused.as_deref().unwrap_or("paused");
            span(why, WARN)
        }
        GoalState::Running => {
            let shared = area.filter(|_| goal.areas.len() > 1);
            let here = if shared.is_some() { " here" } else { "" };
            let agents = count(working_in(goal, shared), "agent");
            span(&format!("{agents}{here}"), INFO)
        }
        GoalState::Waiting | GoalState::Other => span("waiting", MUTED),
    }
}

/// The agents of a goal that work or wait for the user, in the team `area` or
/// in all of them.
fn names(goal: &Goal, area: Option<&str>) -> Vec<Value> {
    let style = |task: &Task| match task.state {
        TaskState::Working => Some(INFO),
        TaskState::NeedsYes | TaskState::NeedsReview => Some(WARN),
        _ => None,
    };
    let named: Vec<_> = goal
        .tasks
        .iter()
        .filter(|task| area.is_none() || task.area.as_deref() == area)
        .filter_map(|task| Some((task.agent.as_deref()?, style(task)?)))
        .collect();
    let mut line: Vec<Value> = named
        .iter()
        .take(NAMES)
        .map(|(agent, style)| span(&format!("{agent} "), style))
        .collect();
    if let Some(more) = named.len().checked_sub(NAMES).filter(|more| *more > 0) {
        line.push(span(&format!("+{more}"), MUTED));
    }
    line
}

/// A goal on the map of `area` or of the project, or in the `middle` of its
/// own.
pub fn goal_card(goal: &Goal, area: Option<&str>, middle: bool, keys: &KeysConfig) -> Card {
    let all = goal.tasks.len();
    let mut first = if goal.state == GoalState::Draft {
        vec![span(&count(all, "task"), MUTED)]
    } else {
        let mut bar = span(&format!(" {} of {all}", goal.done), MUTED);
        bar["progress"] = json!({ "done": goal.done, "total": all });
        vec![bar]
    };
    if goal.areas.len() > 1 && !middle {
        first.push(span(SEPARATOR, MUTED));
        first.push(span(&format!("{} teams", goal.areas.len()), MUTED));
    }
    let draft = goal.state == GoalState::Draft;
    let mut lines = vec![first];
    if middle && draft {
        lines.extend(draft_goal_lines(goal));
    } else {
        lines.push(vec![goal_words(goal, area)]);
    }
    lines.extend(clash_line(&goal.tasks));
    if draft {
        // Nobody works on it.
    } else if middle && goal.tokens > 0 {
        let limit = goal.max_tokens.map(|max| format!(" of {}", tokens(max)));
        let spent = tokens(goal.tokens) + &limit.unwrap_or_default() + " tokens";
        lines.push(vec![span(&spent, MUTED)]);
    } else {
        lines.push(names(goal, area));
    }
    Card {
        title: goal.name.clone(),
        label: "GOAL",
        border: if goal.state == GoalState::Draft {
            "dashed"
        } else {
            "square"
        },
        style: goal_style(goal),
        status: None,
        lines,
        actions: iter::once(action(PLAN, "Read the plan", ""))
            .chain(goal_actions(goal, keys))
            .collect(),
    }
}

fn goal_style(goal: &Goal) -> &'static str {
    match goal.state {
        GoalState::Done => OK,
        GoalState::Draft | GoalState::Running => ACCENT,
        _ if goal.needs() > 0 => ACCENT,
        _ => MUTED,
    }
}

fn goal_actions(goal: &Goal, keys: &KeysConfig) -> Vec<Value> {
    match goal.state {
        GoalState::Draft => goal
            .draft
            .as_ref()
            .map_or_else(Vec::new, |draft| draft_actions(draft, keys)),
        GoalState::Done | GoalState::Stopped => vec![
            action(READ, "Mark as read", &keys.read_goal),
            action(READ_ALL, "Mark every finished goal as read", &keys.read_all),
        ],
        state => vec![
            if state == GoalState::Paused {
                action(GO_ON, "Go on with the goal", &keys.pause_goal)
            } else {
                action(PAUSE, "Pause the goal", &keys.pause_goal)
            },
            action(STOP, "Stop the goal", &keys.stop_goal),
        ],
    }
}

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
        // A state of a newer daemon is no reason to show nothing.
        TaskState::Other => ("busy", MUTED),
    }
}

/// Whether the agent of `task` was at work and is closed until its paused goal
/// goes on, as after the harness started again.
fn is_held(goal: &Goal, task: &Task, agent: Option<&OnMap>) -> bool {
    task.state == TaskState::Working && goal.state == GoalState::Paused && agent.is_none()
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
            vec![span(
                &format!("{} gave up", count(task.closed().len(), "agent")),
                MUTED,
            )],
            vec![span("Needs you: decide", WARN)],
        ],
        TaskState::Done => one("You accepted it", MUTED),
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
    let (word, style) = match task.state {
        TaskState::Draft => draft_word(task),
        _ if is_held(goal, task, agent) => task_word(TaskState::Paused),
        state => task_word(state),
    };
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
        style: if task.state == TaskState::Draft && !task.read && !task.changed {
            MUTED
        } else {
            style
        },
        status: Some(span(word, style)),
        lines,
        actions,
    }
}

fn task_actions(task: &Task, keys: &KeysConfig) -> Vec<Value> {
    let mut actions = Vec::new();
    if task.state == TaskState::Stuck {
        actions.push(action(DECIDE, "Decide what to do", ""));
        actions.push(action(RETRY, "Try with a new agent", &keys.retry_task));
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
    actions
}

/// A goal with a single task: the goal's card, with what its agent does.
pub fn small_goal_card(
    goal: &Goal,
    task: &Task,
    agent: Option<&OnMap>,
    owed: Option<&str>,
    keys: &KeysConfig,
) -> Card {
    let mut card = task_card(goal, task, agent, owed, keys);
    let whose = card.title;
    card.lines[0] = if goal.is_over() || goal.state == GoalState::Draft {
        vec![goal_words(goal, None)]
    } else {
        labelled("Agent: ", &whose, DEFAULT)
    };
    let own = goal_card(goal, None, false, keys);
    Card {
        lines: card.lines,
        actions: card.actions,
        ..own
    }
}

impl Card {
    /// The node Ruvi draws, on `map` at `slot`. `<CR>` enters the map
    /// `opens`.
    pub fn node(
        self,
        id: &str,
        map: Option<&str>,
        (column, row): (i16, i16),
        opens: Option<&str>,
    ) -> Value {
        json!({
            "id": id,
            "title": cut_chars(&self.title, MAX_TEXT),
            "actions": self.actions,
            "card": {
                "label": self.label,
                "border": self.border,
                "style": self.style,
                "status": self.status,
                "lines": self.lines,
                "map": map,
                "place": { "column": column, "row": row },
                "opens": opens,
            },
        })
    }
}
