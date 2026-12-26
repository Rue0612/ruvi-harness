//! The end of the map of teams: its first line, the card to start on, and no
//! line to a card that has no room.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use super::{Drawing, goal_id};
use crate::agents_map_cards::{Cards, DEFAULT, INFO, MUTED, SEPARATOR, WARN, card_id, count, span};
use crate::team_list::{Area, in_area};
use crate::team_map_cards::need_you;

impl Drawing<'_, '_> {
    /// The map, with its first line and the card to start on.
    pub(super) fn finish(mut self, own: &Path) -> Cards {
        let teams = self.scene.teams;
        let goals = teams.goals.len();
        let needs = {
            let mut roots: BTreeSet<&Path> = teams.goals.iter().map(|g| &*g.repo_root).collect();
            roots.extend(self.scene.agents.iter().map(|a| &*a.repo_root));
            roots.into_iter().map(|root| self.needs(root)).sum()
        };
        let mut parts = vec![span(&count(goals, "goal"), DEFAULT)];
        let areas = self.areas_of(own).len();
        if areas > 0 {
            parts.push(span(&count(areas, "team"), DEFAULT));
        }
        parts.push(span(&count(self.scene.agents.len(), "agent"), INFO));
        if needs > 0 {
            parts.push(span(&need_you(needs), WARN));
        }
        if self.left_out > 0 {
            parts.push(span(&format!("{} not shown", self.left_out), WARN));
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
        self.map.edges = edges.into_iter().filter(whole).collect();
        self.map
    }

    /// The first card of the outer map with something that waits for the
    /// user.
    fn first(&self, own: &Path) -> Option<String> {
        let goals = self.goals_of(own);
        let waits = |area: &&&Area| in_area(&goals, &area.id).iter().any(|g| g.needs() > 0);
        let alone = self.alone_in(own);
        let agent = alone.iter().find(|agent| agent.waits());
        let agent = agent.map(|agent| card_id("a", &agent.worktree));
        let mut here = goals.iter().filter(|goal| goal.areas.len() != 1);
        let goal = here.find(|goal| goal.needs() > 0);
        let areas = self.areas_of(own);
        let area = areas.iter().find(waits);
        agent
            .or_else(|| goal.map(|goal| goal_id(None, goal)))
            .or_else(|| area.map(|area| card_id("t", &area.repo_root.join(&area.id))))
    }
}
