//! The end of the tab's cards: its first line, and the card to start on.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use super::{Drawing, project_id, team_id};
use crate::agents_map_cards::{Cards, DEFAULT, MUTED, SEPARATOR, WARN, project_name, span};
use crate::other_ruvis_said::{MOST_RUVIS, There};
use crate::team_list::{Area, in_area};

impl Drawing<'_> {
    /// The cards, with the first line and the card to start on. Ruvi adds to
    /// that line how many cards wait for the user, and the names of the views.
    /// `others` are the other projects.
    pub(super) fn finish(mut self, own: &Path, others: &[(&Path, Option<&There>)]) -> Cards {
        self.map.first = self.first(own);
        self.set_projects(own, others);
        self.set_folders();
        self.set_views();
        self.name_lines();
        let name = match others.len() {
            0 => project_name(own),
            others => format!("{} projects", others + 1),
        };
        self.map.summary = vec![span(&name, DEFAULT)];
        if self.left_out > 0 {
            let left_out = format!("{} not shown", self.left_out);
            let more = [span(SEPARATOR, MUTED), span(&left_out, WARN)];
            self.map.summary.extend(more);
        }
        self.map
    }

    /// Keeps the folders of all the projects on the screen, when there are
    /// several (Ruvi decision `0145`).
    fn set_projects(&mut self, own: &Path, others: &[(&Path, Option<&There>)]) {
        if others.is_empty() {
            return;
        }
        let roots = std::iter::once(own).chain(others.iter().map(|(root, _)| *root));
        // Ruvi takes as many as there are Ruvis.
        self.map.map_folders = roots.take(MOST_RUVIS).map(project_id).collect();
    }

    /// Gives the lines of a goal in several teams the label of the first, which
    /// says its task.
    fn name_lines(&mut self) {
        let mut labels: HashMap<&str, Value> = HashMap::new();
        for node in &mut self.map.nodes {
            let on = node["id"].as_str().and_then(|id| self.map.teams.get(id));
            if let Some(on) = on.filter(|on| on.task.is_none()) {
                let label = &mut node["card"]["label"];
                let first = labels.entry(&on.goal).or_insert_with(|| label.clone());
                label.clone_from(first);
            }
        }
    }

    /// In the folder of this Ruvi's project: the first card that waits for the
    /// user, else the first team where something does, else the first card,
    /// else the folder.
    fn first(&self, own: &Path) -> Option<String> {
        let folder = project_id(own);
        let goals = self.goals_of(own);
        let waits = |area: &&&Area| {
            let of_goals = in_area(&goals, &area.id).iter().any(|g| g.needs() > 0);
            of_goals || self.loose(area).counts().needs > 0
        };
        let id = |node: &Value| node["id"].as_str().map(str::to_owned);
        let mut here = self.map.nodes.iter().filter(|node| {
            let has_actions = node["actions"]
                .as_array()
                .is_some_and(|all| !all.is_empty());
            node["card"]["map"].is_null() && node["id"] != folder && has_actions
        });
        let waiting = here.clone().find(|node| node["card"]["waits"] == true);
        let areas = self.areas_of(own);
        let team = areas.iter().find(waits).map(|area| team_id(own, &area.id));
        waiting
            .and_then(id)
            .or(team)
            .or_else(|| here.next().and_then(id))
            .or(Some(folder))
    }
}
