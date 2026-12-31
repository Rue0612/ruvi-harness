//! What the plan of a project shows as a map and as a board: a card for each
//! stage and each task (harness decision `0113`).
//!
//! Everything comes from the daemon's `roadmap/read`; nothing is guessed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use ruvi_harnessd::backend::permission::cut_chars;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::{
    DEFAULT, INFO, MAX_TEXT, MUTED, OK, SEPARATOR, WARN, card_id, count, span,
};
use crate::roadmap_places::{Slot, places};
use crate::team_map_cards::{ACCENT, FOLDER, action, labelled, need_you};

/// What the plan's card sends to copy the tasks of `TASKS.md`.
pub const IMPORT: &str = "import";
/// What a task's card sends to show all its text: a card cuts long names.
pub const READ: &str = "read";
/// The stage of tasks that name none.
const NO_STAGE: &str = "No stage";
/// Most stages with a card of their own, and where the tasks of the rest go.
/// Each has two cards, so there is still room for the tasks.
const MAX_STAGES: usize = 64;
const OTHER_STAGES: &str = "Other stages";
/// Longest number on a card, in characters: Ruvi takes 24 in a label.
const MAX_LABEL: usize = 24;
/// Most cards of a map with its inner maps, and most links: Ruvi refuses more
/// (`:help plugin-api`).
const MAX_CARDS: usize = 512;
const MAX_LINKS: usize = 1024;

/// How far a task is, as `roadmap/read` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Waits,
    Free,
    Doing,
    Review,
    Done,
}

impl Status {
    /// The columns of the board, from left to right.
    const ALL: [Self; 5] = [
        Self::Waits,
        Self::Free,
        Self::Doing,
        Self::Review,
        Self::Done,
    ];

    const fn column(self) -> &'static str {
        match self {
            Self::Waits => "Waits",
            Self::Free => "Can start",
            Self::Doing => "Working",
            Self::Review => "Needs you",
            Self::Done => "Done",
        }
    }

    const fn style(self) -> &'static str {
        match self {
            Self::Waits => MUTED,
            Self::Free => ACCENT,
            Self::Doing => INFO,
            Self::Review => WARN,
            Self::Done => OK,
        }
    }
}

/// One task of `roadmap/read`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Row {
    pub task: Task,
    pub status: Status,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Task {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub number: Option<String>,
    pub name: String,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub owner: Option<String>,
}

impl Task {
    /// What other cards call it.
    fn called(&self) -> &str {
        self.number.as_deref().unwrap_or(&self.name)
    }

    /// The stage it is in.
    pub fn stage(&self) -> &str {
        self.stage.as_deref().unwrap_or(NO_STAGE)
    }
}

/// The plan `rows` of `project`, as the parts of a `ui/flow` that change.
pub fn cards(project: &str, rows: &[Row]) -> Value {
    let mut drawing = Drawing::new(rows);
    drawing.plan(project);
    // The first link to a card says whose it is, so the stages come first.
    for (place, stage) in drawing.stages.clone().into_iter().enumerate() {
        drawing.stage(place, stage);
    }
    drawing.tasks();
    let columns =
        Status::ALL.map(|status| json!({ "label": status.column(), "style": status.style() }));
    json!({
        "nodes": drawing.nodes,
        "edges": drawing.edges,
        "columns": columns,
        "summary": drawing.summary(),
    })
}

/// All the text of each task, by the id of its card.
pub fn texts(rows: &[Row]) -> HashMap<String, String> {
    let text = |(place, Row { task, .. }): (usize, &Row)| {
        let number = task.number.as_deref().map(|number| format!("{number} "));
        let mut text = format!("{}{}", number.unwrap_or_default(), task.name);
        if !task.needs.is_empty() {
            text = format!("{text}{SEPARATOR}needs {}", task.needs.join(", "));
        }
        (task_card(place, task), text)
    };
    rows.iter().enumerate().map(text).collect()
}

/// How many of `rows` are at each status.
struct Counts {
    all: usize,
    at: [usize; Status::ALL.len()],
}

impl Counts {
    fn of<'a>(rows: impl Iterator<Item = &'a Row>) -> Self {
        let mut at = [0; Status::ALL.len()];
        for row in rows {
            at[row.status as usize] += 1;
        }
        Self {
            all: at.iter().sum(),
            at,
        }
    }

    const fn at(&self, status: Status) -> usize {
        self.at[status as usize]
    }
}

/// What one card shows.
#[derive(Default)]
struct Card<'a> {
    title: &'a str,
    label: &'a str,
    border: &'static str,
    style: &'static str,
    /// The column of the board it is in. Without one it is only on the map.
    column: Option<&'static str>,
    /// The map that `<CR>` enters.
    opens: Option<&'a str>,
    slot: Option<Slot>,
    status: Option<Value>,
    /// Whether the user has to do something here.
    waits: bool,
    lines: Vec<Vec<Value>>,
    actions: Vec<Value>,
}

struct Drawing<'a> {
    rows: &'a [Row],
    /// Every stage, in the order of the plan.
    stages: Vec<&'a str>,
    /// The stage of each task, by its place in `stages`.
    stage_of: Vec<usize>,
    /// The place of each task, by its number and its id.
    places: BTreeMap<&'a str, usize>,
    nodes: Vec<Value>,
    edges: Vec<Value>,
    /// Tasks for which there is no room.
    left_out: usize,
}

/// The id of the task's card at `place`.
fn task_card(place: usize, task: &Task) -> String {
    let id = task.id.clone().unwrap_or_else(|| place.to_string());
    card_id("t", Path::new(&id))
}

/// The name of the map of a stage.
fn stage_map(stage: usize) -> String {
    format!("stage-{stage}")
}

const PLAN: &str = "plan";

impl<'a> Drawing<'a> {
    fn new(rows: &'a [Row]) -> Self {
        let (mut stages, mut stage_of) = (Vec::new(), Vec::new());
        let mut places = BTreeMap::new();
        for (place, row) in rows.iter().enumerate() {
            let known = stages.iter().position(|at| *at == row.task.stage());
            stage_of.push(known.unwrap_or_else(|| {
                if stages.len() < MAX_STAGES {
                    let rest = stages.len() == MAX_STAGES - 1;
                    stages.push(if rest { OTHER_STAGES } else { row.task.stage() });
                }
                stages.len() - 1
            }));
            let names = [&row.task.number, &row.task.id];
            places.extend(names.into_iter().flatten().map(|name| (&**name, place)));
        }
        Self {
            rows,
            stages,
            stage_of,
            places,
            nodes: Vec::new(),
            edges: Vec::new(),
            left_out: 0,
        }
    }

    fn link(&mut self, from: &str, to: &str, style: &str) {
        if self.edges.len() < MAX_LINKS {
            let link = json!({ "from": from, "to": to, "style": style });
            self.edges.push(link);
        }
    }

    /// Adds a card on `map`. Without a slot, Ruvi finds room for it.
    fn put(&mut self, id: &str, map: Option<&str>, card: &Card<'_>) {
        self.nodes.push(json!({
            "id": id,
            "title": cut_chars(card.title, MAX_TEXT),
            "group": card.column,
            "actions": card.actions,
            "card": {
                "label": cut_chars(card.label, MAX_LABEL),
                "border": card.border,
                "style": card.style,
                "status": card.status,
                "waits": card.waits,
                "lines": card.lines,
                "map": map,
                "opens": card.opens,
                "place": card.slot.map(|(column, row)| json!({ "column": column, "row": row })),
            },
        }));
    }

    /// The card in the middle of the outer map.
    fn plan(&mut self, project: &str) {
        let counts = Counts::of(self.rows.iter());
        let done = counts.at(Status::Done);
        let mut lines = Vec::new();
        if counts.all == 0 {
            lines.push(vec![span("No tasks yet", MUTED)]);
        } else {
            let said = format!("  {done} of {}", counts.all);
            let bar = json!({ "text": "", "progress": { "done": done, "total": counts.all } });
            lines.push(vec![bar, span(&said, MUTED)]);
        }
        lines.extend(needs_you(&counts));
        let card = Card {
            title: project,
            label: "PLAN",
            border: "double",
            style: ACCENT,
            lines,
            actions: vec![action(IMPORT, "copy the tasks of TASKS.md", "")],
            ..Card::default()
        };
        self.put(PLAN, None, &card);
    }

    /// A stage: a card on the outer map, and the middle of its own.
    fn stage(&mut self, place: usize, stage: &str) {
        let rows = self.rows.iter().zip(&self.stage_of);
        let rows = rows.filter(|(_, at)| **at == place).map(|(row, _)| row);
        let counts = Counts::of(rows);
        let (done, free) = (counts.at(Status::Done), counts.at(Status::Free));
        let mut said = count(counts.all, "task");
        if free > 0 {
            said = format!("{said}{SEPARATOR}{free} can start");
        }
        let mut lines = vec![vec![span(&said, MUTED)]];
        lines.extend(needs_you(&counts));
        let busy = counts.at(Status::Doing) + counts.at(Status::Review) > 0;
        let style = match (done == counts.all, busy) {
            (true, _) => OK,
            (_, true) => ACCENT,
            _ => INFO,
        };
        let (map, outer) = (stage_map(place), format!("outer-{place}"));
        let card = Card {
            title: stage,
            label: "STAGE",
            border: FOLDER,
            style,
            lines,
            ..Card::default()
        };
        self.put(&map, Some(&map), &card);
        let opens = Some(&*map);
        self.put(&outer, None, &Card { opens, ..card });
        self.link(PLAN, &outer, if busy { ACCENT } else { DEFAULT });
    }

    fn tasks(&mut self) {
        let rows = self.rows;
        let room = MAX_CARDS.saturating_sub(self.nodes.len());
        self.left_out = rows.len().saturating_sub(room);
        // On its stage's map, a task goes after the ones it needs there.
        let mut beside = vec![BTreeMap::new(); self.stages.len()];
        for (place, row) in rows.iter().enumerate().take(room) {
            let needs = row.task.needs.iter().filter_map(|need| self.place(need));
            let here = |need: &usize| *need < room && self.stage_of[*need] == self.stage_of[place];
            let needs: BTreeSet<usize> = needs.filter(here).collect();
            beside[self.stage_of[place]].insert(place, needs);
        }
        let slots: BTreeMap<usize, Slot> = beside.iter().flat_map(places).collect();
        let mut links = Vec::new();
        for (place, needs) in beside.iter().flatten() {
            let (id, map) = (
                task_card(*place, &rows[*place].task),
                stage_map(self.stage_of[*place]),
            );
            if needs.is_empty() {
                self.link(&map, &id, DEFAULT);
            }
            let from = needs.iter().map(|need| task_card(*need, &rows[*need].task));
            links.extend(from.map(|from| (from, id.clone())));
        }
        // The board has them in the order of the plan.
        for (place, row) in rows.iter().enumerate().take(room) {
            let map = stage_map(self.stage_of[place]);
            let card = Card {
                slot: slots.get(&place).copied(),
                ..self.task(place, row)
            };
            self.put(&task_card(place, &row.task), Some(&map), &card);
        }
        for (from, to) in links {
            self.link(&from, &to, ACCENT);
        }
    }

    fn task(&self, place: usize, row: &'a Row) -> Card<'a> {
        let (task, status) = (&row.task, row.status);
        let style = status.style();
        let owner = task.owner.as_deref();
        let mut lines = vec![match owner {
            Some(owner) => vec![span(owner, DEFAULT)],
            None => vec![span("nobody", MUTED)],
        }];
        let missing = |need: &&String| {
            let place = self.place(need);
            place.is_none_or(|place| self.rows[place].status != Status::Done)
        };
        let needs: Vec<&str> = match status {
            Status::Waits => {
                let missing = task.needs.iter().filter(missing);
                missing.map(|need| self.called(need)).collect()
            }
            _ => Vec::new(),
        };
        if !needs.is_empty() {
            lines.push(labelled("Needs: ", &needs.join(", "), DEFAULT));
        }
        if matches!(status, Status::Doing | Status::Review) {
            let after = |row: &&Row| {
                let needs = row
                    .task
                    .needs
                    .iter()
                    .any(|need| self.place(need) == Some(place));
                needs && row.status == Status::Waits
            };
            let after = self.rows.iter().filter(after).map(|row| row.task.called());
            let after: Vec<&str> = after.collect();
            if !after.is_empty() {
                lines.push(labelled("Then: ", &after.join(", "), MUTED));
            }
        }
        Card {
            title: &task.name,
            label: task.number.as_deref().unwrap_or_default(),
            border: "none",
            style,
            column: Some(status.column()),
            actions: vec![action(READ, "read it whole", "")],
            status: Some(span(&status.column().to_lowercase(), style)),
            waits: status == Status::Review,
            lines,
            ..Card::default()
        }
    }

    /// The place of the task that `need` names.
    fn place(&self, need: &str) -> Option<usize> {
        self.places.get(need).copied()
    }

    fn called<'n>(&self, need: &'n str) -> &'n str
    where
        'a: 'n,
    {
        let place = self.place(need);
        place.map_or(need, |place| self.rows[place].task.called())
    }

    /// The first line: how many tasks are where. Ruvi adds how many wait for
    /// the user.
    fn summary(&self) -> Vec<Value> {
        let counts = Counts::of(self.rows.iter());
        let open = counts.all - counts.at(Status::Done);
        let mut parts = vec![span(&format!("{open} open"), DEFAULT)];
        let mut say = |number: usize, said: String, style: &str| {
            if number > 0 {
                parts.push(span(SEPARATOR, MUTED));
                parts.push(span(&said, style));
            }
        };
        let (free, doing) = (counts.at(Status::Free), counts.at(Status::Doing));
        say(free, format!("{free} can start"), ACCENT);
        say(doing, format!("{doing} working"), INFO);
        let left_out = self.left_out;
        say(left_out, format!("{left_out} not shown"), WARN);
        parts
    }
}

/// The line that says how many tasks need the user, if any does.
fn needs_you(counts: &Counts) -> Option<Vec<Value>> {
    let number = counts.at(Status::Review);
    (number > 0).then(|| vec![span(&need_you(number), WARN)])
}

#[cfg(test)]
#[path = "roadmap_cards_tests.rs"]
mod tests;
