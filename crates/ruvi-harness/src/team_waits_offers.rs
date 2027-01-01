//! The teams that other projects share with this one, in the pending list
//! (harness decision `0153`).

use std::path::Path;

use ruvi_harnessd::worktrees::project_key;

use super::TeamWaits;
use crate::areas_share::{Offer, offers};
use crate::home_facts::Place;

/// What the daemon's last answer is good for.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Known {
    /// There was none.
    #[default]
    Nothing,
    /// The agents. Teams are off.
    Agents,
    Teams,
}

impl TeamWaits {
    /// The teams that the other open projects share with `own`.
    pub(super) fn offers(&self, own: Option<&Path>, place: &Place) -> Vec<Offer> {
        let state = self.lock();
        // Without its teams there is no telling which are answered.
        let Some(root) = own.filter(|_| state.told == Known::Teams) else {
            return Vec::new();
        };
        let areas = state.teams.areas.iter();
        let here: Vec<_> = areas.filter(|area| area.repo_root == root).collect();
        offers(&place.others.projects(own), &project_key(root), &here)
    }

    /// The offer with `id` in the pending list, while it waits.
    pub fn find_offer(&self, id: &str) -> Option<Offer> {
        let state = self.lock();
        let mut offers = state.offers.iter();
        offers.find(|offer| offer.item().id == id).cloned()
    }
}
