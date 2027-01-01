//! What each card of the team map says and can do. Where it goes is in
//! `team_map`.
//!
//! Every word and number comes from the daemon or from what waits for the
//! user in this Ruvi; nothing is guessed.

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use crate::agents_map_cards::{DEFAULT, INFO, MAX_TEXT, MUTED, OK, SEPARATOR, WARN, count, span};
use crate::roadmap_cards::IMPORT;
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
/// Opens the project's chat about a goal.
pub const TALK: &str = "talk";
/// Shows what each task of a goal does.
pub const STEPS: &str = "steps";

/// Most agents that a goal's card names.
const NAMES: usize = 2;
/// The shape of a team's card: a folder, with its label on the tab.
pub const FOLDER: &str = "folder";
/// A folder that fills the tab, with the other cards of its map inside, and a
/// line over some of them (Ruvi decision `0140`).
pub const OPEN_FOLDER: &str = "open-folder";
pub const HEADING: &str = "heading";
/// The most lines Ruvi takes in a card.
pub const MAX_LINES: usize = 4;

/// Where a card is.
#[derive(Clone, Copy, Default)]
pub struct Spot<'a> {
    /// The map it is on. None is the outer one.
    pub map: Option<&'a str>,
    /// The id of the line it stands under, in a folder.
    pub under: Option<&'a str>,
    /// The map it opens.
    pub opens: Option<&'a str>,
}

/// A card before it has a place.
pub struct Card {
    pub title: String,
    pub label: &'static str,
    pub border: &'static str,
    pub style: &'static str,
    pub status: Option<Value>,
    /// Whether it is the card to answer. Ruvi counts these over all the maps,
    /// so each thing to answer is on one of them.
    pub waits: bool,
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

/// What a project has now, for the few words that its folder says closed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Holds {
    /// The teams with something to do.
    pub teams: usize,
    pub agents: usize,
    /// How many things in it wait for the user.
    pub needs: usize,
    /// Whether one of its agents works now.
    pub at_work: bool,
}

/// The folder of a project. Its lines show while it is closed, in one row as
/// long as there is room: what matters most is short and comes first.
pub fn project_card(name: &str, holds: Holds) -> Card {
    let inside = match holds {
        Holds { teams: 1.., .. } => count(holds.teams, "team"),
        Holds { agents: 0, .. } => "no agents yet".to_owned(),
        Holds { agents, .. } => count(agents, "agent"),
    };
    let mut lines = vec![vec![span(&inside, MUTED)]];
    if holds.needs > 0 {
        let words = need_you(holds.needs);
        let number = holds.needs.to_string();
        lines.push(vec![
            span(&format!("▲ {number}"), WARN),
            span(&words[number.len()..], WARN),
        ]);
    } else if holds.at_work {
        lines.push(vec![span("● working", MUTED)]);
    }
    Card {
        title: name.to_owned(),
        label: "PROJECT",
        border: FOLDER,
        style: INFO,
        status: None,
        waits: false,
        lines,
        actions: Vec::new(),
    }
}

/// What copies the tasks of `TASKS.md` to the plan.
pub fn copy_tasks(keys: &KeysConfig) -> Value {
    action(IMPORT, "copy TASKS.md", &keys.copy_tasks)
}

/// How many of `all` tasks are `done`, as a bar.
pub fn tasks_bar(done: usize, all: usize) -> Vec<Value> {
    let mut bar = span(&format!(" {done} of {all}"), MUTED);
    bar["progress"] = json!({ "done": done, "total": all });
    vec![bar]
}

/// What a team has besides its goals: agents and tasks of the plan.
#[derive(Clone, Copy, Debug, Default)]
pub struct Besides {
    /// Its agents that work on no goal.
    pub agents: usize,
    /// The tasks of the plan that are left, those of its agents too.
    pub tasks: usize,
    /// How many of them wait for the user.
    pub needs: usize,
}

/// How many agents work on `goal` in the team `area`, or in all of them.
pub fn working_in(goal: &Goal, area: Option<&str>) -> usize {
    let here = |t: &&Task| area.is_none() || t.area.as_deref() == area;
    goal.working().filter(here).count()
}

/// A team with something to do, closed: a folder.
pub fn team_card(area: &Area, goals: &[&Goal], besides: &Besides) -> Card {
    let agents: usize = goals.iter().map(|g| working_in(g, Some(&area.id))).sum();
    let agents = agents + besides.agents;
    let needs: usize = goals.iter().map(|goal| goal.needs()).sum();
    let holds = [goals.len(), besides.tasks];
    team_folder(&area.name, holds, agents, needs + besides.needs)
}

/// The closed folder of a team, which `holds` so many goals and other tasks.
pub fn team_folder(name: &str, holds: [usize; 2], agents: usize, needs: usize) -> Card {
    let number = match holds {
        [goals, 0] => count(goals, "goal"),
        [0, tasks] => count(tasks, "task"),
        [goals, tasks] => format!(
            "{}{SEPARATOR}{}",
            count(goals, "goal"),
            count(tasks, "task")
        ),
    };
    let mut lines = vec![vec![span(&number, MUTED)]];
    if needs > 0 {
        lines.push(vec![span(&need_you(needs), WARN)]);
    }
    // The room below the last line, as the folder has when it is not full.
    lines.push(Vec::new());
    Card {
        title: name.to_owned(),
        label: "TEAM",
        border: FOLDER,
        // Ruvi gives a folder of no style the theme's colour for teams.
        style: DEFAULT,
        status: (agents > 0).then(|| span(&count(agents, "agent"), MUTED)),
        waits: false,
        lines,
        actions: Vec::new(),
    }
}

/// A line over some cards of a folder, with nothing to do on it.
pub fn heading(title: &str) -> Card {
    Card {
        title: title.to_owned(),
        label: "",
        border: HEADING,
        style: MUTED,
        status: None,
        waits: false,
        lines: Vec::new(),
        actions: Vec::new(),
    }
}

/// How far a goal is, of this project or of another Ruvi's.
pub struct Pace {
    pub state: GoalState,
    pub done: usize,
    /// How many tasks have not started.
    pub next: usize,
    /// How many it has, without those that the user left out.
    pub total: usize,
    /// How many things in it wait for the user.
    pub needs: usize,
}

impl Pace {
    fn of(goal: &Goal) -> Self {
        Self {
            state: goal.state,
            done: goal.done,
            next: goal.tasks.iter().filter(|task| task.is_next()).count(),
            total: goal.total(),
            needs: goal.needs(),
        }
    }

    pub const fn style(&self) -> &'static str {
        match self.state {
            GoalState::Done => OK,
            GoalState::Draft | GoalState::Running => ACCENT,
            _ if self.needs > 0 => ACCENT,
            _ => MUTED,
        }
    }

    /// Where it is, in a few words, and `paused` says why it is. None while it
    /// runs: then its agents say that.
    pub fn words(&self, paused: Option<&str>) -> Option<Value> {
        Some(match self.state {
            GoalState::Running => return None,
            GoalState::Draft => span("▲ plan needs you", WARN),
            GoalState::Done => span("● done, not read", OK),
            GoalState::Stopped => span("stopped, not read", MUTED),
            // Said first: nothing goes on until the user says so.
            GoalState::Paused if self.needs > 0 => {
                span(&format!("paused{SEPARATOR}{}", need_you(self.needs)), WARN)
            }
            _ if self.needs > 0 => span(&need_you(self.needs), WARN),
            GoalState::Paused => span(paused.unwrap_or("paused"), WARN),
            GoalState::Waiting | GoalState::Other => span("waiting", MUTED),
        })
    }

    /// For its line in a folder: `also` are the other teams that work on it.
    pub fn bar(&self, also: &[&str]) -> Value {
        let mut words = if self.state == GoalState::Draft {
            count(self.total, "task")
        } else {
            format!(" {} of {}", self.done, self.total)
        };
        if self.next > 0 {
            words = format!("{words}  {} next", self.next);
        }
        if !also.is_empty() {
            words = format!("{words}{SEPARATOR}also in {}", also.join(", "));
        }
        let mut said = span(&words, MUTED);
        if self.state != GoalState::Draft {
            said["progress"] = json!({ "done": self.done, "total": self.total });
        }
        said
    }
}

/// What the agents of a goal that runs do, in the team `area` or in all.
fn at_work(goal: &Goal, area: Option<&str>) -> Value {
    let needs = goal.needs();
    if needs > 0 {
        return span(&need_you(needs), WARN);
    }
    let shared = area.filter(|_| goal.areas.len() > 1);
    let here = if shared.is_some() { " here" } else { "" };
    let agents = count(working_in(goal, shared), "agent");
    span(&format!("{agents}{here}"), INFO)
}

/// The agents of a goal that work or wait for the user, in the team `area` or
/// in all of them.
fn names(goal: &Goal, area: Option<&str>) -> Vec<Value> {
    let marker = |task: &Task| match task.state {
        TaskState::Working => Some(("●", INFO)),
        TaskState::NeedsYes | TaskState::NeedsReview => Some(("▲", WARN)),
        _ => None,
    };
    let named: Vec<_> = goal
        .tasks
        .iter()
        .filter(|task| area.is_none() || task.area.as_deref() == area)
        .filter_map(|task| Some((task.agent.as_deref()?, marker(task)?)))
        .collect();
    let mut line: Vec<Value> = named
        .iter()
        .take(NAMES)
        .map(|(agent, (mark, style))| span(&format!("{mark} {agent} "), style))
        .collect();
    if let Some(more) = named.len().checked_sub(NAMES).filter(|more| *more > 0) {
        line.push(span(&format!("+{more}"), MUTED));
    }
    line
}

/// A goal in the folder of `area` or of the project: a line that shows only
/// the first of its `lines`. The board shows them all.
pub fn goal_card(goal: &Goal, area: Option<&str>, also: &[&str], keys: &KeysConfig) -> Card {
    let pace = Pace::of(goal);
    let mut lines = vec![vec![pace.bar(also)]];
    let is_running = matches!(goal.state, GoalState::Running);
    if goal.state == GoalState::Draft {
        lines.extend(draft_goal_lines(goal));
    } else {
        if is_running {
            lines.push(vec![at_work(goal, area)]);
        }
        lines.extend(clash_line(&goal.tasks));
        lines.extend(Some(names(goal, area)).filter(|names| !names.is_empty()));
    }
    lines.truncate(MAX_LINES);
    let see = [
        action(PLAN, "Read the plan", &keys.goal_plan),
        action(STEPS, "See all of its tasks", &keys.goal_tasks),
    ];
    Card {
        title: goal.name.clone(),
        label: "GOAL",
        border: HEADING,
        style: pace.style(),
        status: pace.words(goal.paused.as_deref()),
        waits: false,
        lines,
        actions: see.into_iter().chain(goal_actions(goal, keys)).collect(),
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
    /// The node Ruvi draws at `spot`.
    pub fn node(self, id: &str, spot: Spot<'_>) -> Value {
        json!({
            "id": id,
            "title": cut_chars(&self.title, MAX_TEXT),
            "actions": self.actions,
            "card": {
                "label": self.label,
                "border": self.border,
                "style": self.style,
                "status": self.status,
                "waits": self.waits,
                "lines": self.lines,
                "map": spot.map,
                "under": spot.under,
                "opens": spot.opens,
            },
        })
    }
}

#[cfg(test)]
#[path = "team_map_cards_tests.rs"]
mod tests;
