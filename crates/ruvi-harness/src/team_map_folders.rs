//! The folders of the timeline: one for each version of the plan (decision
//! `0134`). A version is the `stage` of its tasks.

use std::path::Path;

use ruvi_harnessd::backend::permission::cut_chars;
use serde_json::{Value, json};

use super::plan::MAX_LABEL;
use super::{Drawing, MAX_CARDS};
use crate::agents_map_cards::{DEFAULT, INFO, MAX_TEXT, MUTED, OK, OPEN, WARN, card_id, span};
use crate::roadmap_cards::Status;
use crate::team_map_cards::{ACCENT, FOLDER};

/// Most folders that Ruvi takes (`:help plugin-api`).
const MAX_FOLDERS: usize = 32;
/// The folder of what has no version, or one that got no folder.
const OTHER: &str = "Other";
/// The folder of all the tasks, when none has a version.
const TASKS: &str = "Tasks";
const DECISIONS: &str = "Decisions";

/// The versions that have a folder, in the order of the plan.
#[derive(Default)]
pub(super) struct Versions<'a> {
    names: Vec<&'a str>,
    /// Whether the decisions have a folder too.
    decided: bool,
}

impl Versions<'_> {
    /// The most folders there can be: also that of the rest.
    fn folders(&self) -> usize {
        match self.names.len() + usize::from(self.decided) {
            0 => 0,
            folders => folders + 1,
        }
    }

    /// What the folder of the rest is called.
    const fn rest(&self) -> &'static str {
        if self.names.is_empty() { TASKS } else { OTHER }
    }
}

/// How many tasks of a folder are at each status.
#[derive(Clone, Copy, Default)]
struct Counts {
    all: usize,
    done: usize,
    doing: usize,
    review: usize,
}

impl Counts {
    fn add(&mut self, status: Status) {
        self.all += 1;
        match status {
            Status::Done => self.done += 1,
            Status::Doing => self.doing += 1,
            Status::Review => self.review += 1,
            Status::Waits | Status::Free => {}
        }
    }

    /// The style of the folder, and what its last line says.
    fn state(self) -> (&'static str, Vec<Value>) {
        if self.done == self.all {
            return (OK, vec![span("✓ done", OK)]);
        }
        let now = [("▲", self.review, WARN), ("●", self.doing, INFO)];
        let mut line: Vec<Value> = Vec::new();
        for (mark, count, style) in now.into_iter().filter(|(_, count, _)| *count > 0) {
            let gap = if line.is_empty() { "" } else { "  " };
            line.push(span(&format!("{gap}{mark} {count}"), style));
        }
        if line.is_empty() {
            (DEFAULT, vec![span("not yet", MUTED)])
        } else {
            (INFO, line)
        }
    }

    fn node(self, id: &str, name: &str) -> Value {
        let (style, state) = self.state();
        let mut bar = span("", OK);
        bar["progress"] = json!({ "done": self.done, "total": self.all });
        json!({
            "id": id,
            "title": format!("{} of {}", self.done, self.all),
            "actions": [],
            "card": {
                "label": cut_chars(name, MAX_LABEL),
                "border": FOLDER,
                "style": style,
                "lines": [[bar], state],
            },
        })
    }
}

fn folder_id(name: Option<&str>) -> String {
    // No version is called like that one: a stage has no line break.
    card_id("v", Path::new(name.unwrap_or("\n")))
}

impl Drawing<'_> {
    /// Finds the versions of the plan. The last folder is for the rest.
    pub(super) fn find_versions(&mut self, own: &Path) {
        let Some(plan) = self.plan_of(own) else {
            return;
        };
        self.versions.decided = plan.decided().all() > 0;
        // Beside the folder of the rest, and that of the decisions.
        let most = MAX_FOLDERS - 1 - usize::from(self.versions.decided);
        let rows = plan.rows();
        let names = &mut self.versions.names;
        for stage in rows.iter().filter_map(|row| row.task.stage.as_deref()) {
            if names.len() < most && !names.contains(&stage) {
                names.push(stage);
            }
        }
    }

    /// The most cards that fit beside the folders.
    pub(super) fn room(&self) -> usize {
        MAX_CARDS - self.versions.folders()
    }

    /// The place of the folder of the task at `at`; after the versions, the
    /// one of the rest.
    fn version(&self, at: Option<usize>) -> usize {
        let names = &self.versions.names;
        let stage = at.and_then(|at| self.scene.plan.rows()[at].task.stage.as_deref());
        let its = stage.and_then(|stage| names.iter().position(|name| *name == stage));
        its.unwrap_or(names.len())
    }

    /// Puts each piece of work in the folder of its version, and adds the
    /// folders.
    pub(super) fn set_folders(&mut self) {
        if self.versions.folders() == 0 {
            return;
        }
        let versions = self.versions.names.iter().map(|name| Some(*name));
        let names: Vec<Option<&str>> = versions.chain([None]).collect();
        let rows = self.scene.plan.rows().iter();
        let mut statuses: Vec<Status> = rows.map(|row| row.status).collect();
        let mut counts = vec![Counts::default(); names.len()];
        for work in &self.works {
            let version = self.version(work.task);
            // Who works on a task knows better than the plan how far it is.
            match work.task {
                Some(at) => statuses[at] = work.status,
                None => counts[version].add(work.status),
            }
            let card = &mut self.map.nodes[work.node]["card"];
            card["folder"] = json!(folder_id(names[version]));
            if card["map"].is_null() {
                // Ruvi takes one with neither for a card of the timeline alone.
                card["place"] = json!({ "column": 0, "row": 0 });
            }
        }
        for (at, status) in statuses.into_iter().enumerate() {
            counts[self.version(Some(at))].add(status);
        }
        let shown = names
            .iter()
            .zip(counts)
            .filter(|(_, counts)| counts.all > 0);
        for (name, counts) in shown {
            let id = folder_id(*name);
            let node = counts.node(&id, name.unwrap_or(self.versions.rest()));
            self.map.nodes.push(node);
            self.map.folders.push(id);
        }
        let next = self.map.folders.windows(2);
        let next = next.map(|two| json!({ "from": two[0], "to": two[1], "style": DEFAULT }));
        // Before the others, which may be too many.
        let lines: Vec<Value> = next.collect();
        self.map.edges.splice(0..0, lines);
        self.add_decisions();
    }

    /// Adds the folder of the decisions, with those that have room.
    fn add_decisions(&mut self) {
        let decided = self.scene.plan.decided();
        if !self.versions.decided {
            return;
        }
        let folder = card_id("d", Path::new(""));
        let room = MAX_CARDS.saturating_sub(self.map.nodes.len() + 1);
        let shown = &decided.decisions[..room.min(decided.decisions.len())];
        let mut lines = Vec::new();
        if shown.len() < decided.all() {
            lines.push(vec![span(&format!("{} shown", shown.len()), MUTED)]);
        }
        self.map.nodes.push(json!({
            "id": folder,
            "title": format!("{} ADRs", decided.all()),
            "actions": [],
            "card": { "label": DECISIONS, "border": FOLDER, "style": ACCENT, "lines": lines },
        }));
        for decision in shown {
            let id = card_id("d", Path::new(&decision.path));
            self.map.nodes.push(json!({
                "id": id,
                "title": cut_chars(&decision.title, MAX_TEXT),
                "actions": [{ "id": OPEN, "label": "open it" }],
                "card": {
                    "label": cut_chars(&decision.number, MAX_LABEL),
                    "style": ACCENT,
                    "folder": folder,
                    "status": span(&self.followed_in(&decision.number), MUTED),
                },
            }));
            let file = self.scene.own.map(|own| own.join(&decision.path));
            self.map.decisions.extend(file.map(|file| (id, file)));
        }
        self.map.folders.push(folder);
    }

    /// The versions with a task that follows the decision `number`.
    fn followed_in(&self, number: &str) -> String {
        let rows = self.scene.plan.rows().iter();
        let its = rows.filter(|row| row.task.adr.as_deref() == Some(number));
        let mut stages: Vec<&str> = Vec::new();
        for stage in its.filter_map(|row| row.task.stage.as_deref()) {
            if !stages.contains(&stage) {
                stages.push(stage);
            }
        }
        stages.join(", ")
    }
}

#[cfg(test)]
#[path = "team_map_folders_tests.rs"]
mod tests;
