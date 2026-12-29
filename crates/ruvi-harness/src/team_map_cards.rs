//! What each card of the team map says and can do. Where it goes is in
//! `team_map`.
//!
//! Every word and number comes from the daemon or from what waits for the
//! user in this Ruvi; nothing is guessed.

use std::iter;

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use crate::agents_map_cards::{DEFAULT, INFO, MAX_TEXT, MUTED, OK, SEPARATOR, WARN, count, span};
use crate::team_list::{Area, Goal, GoalState, Task, TaskState};
use crate::team_map_clashes::clash_line;
use crate::team_map_drafts::{PLAN, draft_actions, draft_goal_lines};

/// Styles of Ruvi's `ui/flow` that only this map uses.
pub const ACCENT: &str = "accent";
pub const RISK: &str = "risk";

/// What the cards send for each thing they can do.
pub const PAUSE: &str = "pause";
pub const GO_ON: &str = "go_on";
pub const STOP: &str = "stop";
pub const ACCEPT: &str = "accept";
/// What the card of one agent sends.
pub const PAUSE_AGENT: &str = "pause_agent";
pub const GO_ON_AGENT: &str = "go_on_agent";
pub const STOP_AGENT: &str = "stop_agent";
pub const REPLACE: &str = "replace_agent";
/// What the user writes to every agent of a goal.
pub const WRITE: &str = "write";
/// In that box. Ruvi takes 48 characters.
const WRITE_HINT: &str = "They read it before their next turn";
pub const RETRY: &str = "retry";
pub const DECIDE: &str = "decide";
pub const READ: &str = "read";
pub const READ_ALL: &str = "read_all";
pub const ALL_TEAMS: &str = "all_teams";

/// Most agents that a goal's card names.
const NAMES: usize = 2;
/// The shape of a team's card: a folder, with its label on the tab.
pub const FOLDER: &str = "folder";
/// The most lines Ruvi takes in a card.
pub const MAX_LINES: usize = 4;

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
        (done + goal.done, all + goal.total())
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
pub fn goal_words(goal: &Goal, area: Option<&str>) -> Value {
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
    let all = goal.total();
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

/// The box where the user writes to every agent of a goal.
fn write_action(keys: &KeysConfig) -> Value {
    let mut write = action(WRITE, "Write to all its agents", &keys.write_all);
    write["input"] = json!(true);
    write["placeholder"] = json!(WRITE_HINT);
    write
}

pub fn goal_actions(goal: &Goal, keys: &KeysConfig) -> Vec<Value> {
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
            write_action(keys),
            if state == GoalState::Paused {
                action(GO_ON, "Go on with the goal", &keys.pause_goal)
            } else {
                action(PAUSE, "Pause the goal", &keys.pause_goal)
            },
            action(STOP, "Stop the goal", &keys.stop_goal),
        ],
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
