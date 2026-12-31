//! The end of the map of teams: its first line, the card to start on, and no
//! line to a card that has no room.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use super::{Drawing, goal_id};
use crate::agents_map_cards::{
    Cards, DEFAULT, MUTED, SEPARATOR, WARN, card_id, project_name, span,
};
use crate::team_list::{Area, in_area};

/// Most lines over all the maps: Ruvi refuses more (`:help plugin-api`).
const MAX_EDGES: usize = 1024;

impl Drawing<'_, '_> {
    /// The map, with its first line and the card to start on. Ruvi adds to
    /// that line how many cards wait for the user, and the names of the views.
    pub(super) fn finish(mut self, own: &Path) -> Cards {
        self.set_folders();
        self.set_views();
        let mut parts = vec![span(&project_name(own), DEFAULT)];
        if self.left_out > 0 {
            parts.push(span(&format!("{} not shown", self.left_out), WARN));
        }
        let lines = self.keep_edges();
        if lines > 0 {
            parts.push(span(&format!("{lines} lines not shown"), WARN));
        }
        for part in parts {
            if !self.map.summary.is_empty() {
                self.map.summary.push(span(SEPARATOR, MUTED));
            }
            self.map.summary.push(part);
        }
        self.map.first = self.first(own);
        let shown = self.map.nodes.iter().filter_map(|node| node["id"].as_str());
        self.places.keep(&shown.collect());
        self.map
    }

    /// Leaves only the lines between two cards that Ruvi takes: how many it
    /// had to leave out. Those of this Ruvi's project come first.
    fn keep_edges(&mut self) -> usize {
        let known: BTreeSet<&str> = self
            .map
            .nodes
            .iter()
            .filter_map(|node| node["id"].as_str())
            .collect();
        let whole = |edge: &Value| {
            let has = |end: &str| edge[end].as_str().is_some_and(|id| known.contains(id));
            has("from") && has("to")
        };
        let edges = std::mem::take(&mut self.map.edges);
        let mut edges: Vec<_> = edges.into_iter().filter(whole).collect();
        let left_out = edges.len().saturating_sub(MAX_EDGES);
        edges.truncate(MAX_EDGES);
        self.map.edges = edges;
        left_out
    }

    /// The first card of the outer map with something that waits for the
    /// user.
    fn first(&self, own: &Path) -> Option<String> {
        let goals = self.goals_of(own);
        let waits = |area: &&&Area| {
            let of_goals = in_area(&goals, &area.id).iter().any(|g| g.needs() > 0);
            of_goals || self.loose(area).counts().needs > 0
        };
        let alone = self.no_team(own);
        let agent = alone.iter().find(|agent| agent.waits());
        let agent = agent.map(|agent| agent.card_id());
        let mut here = goals.iter().filter(|goal| goal.areas.len() != 1);
        let goal = here.find(|goal| goal.needs() > 0);
        let areas = self.areas_of(own);
        let area = areas.iter().find(waits);
        agent
            .or_else(|| goal.map(|goal| goal_id(None, goal)))
            .or_else(|| area.map(|area| card_id("t", &area.repo_root.join(&area.id))))
    }
}
