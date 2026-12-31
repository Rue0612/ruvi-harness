//! A [`Team`] read back from where it was saved.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::talk::Agreement;
use super::{Team, Work};
use crate::plan::Plan;

/// What was saved, before it is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedTeam {
    plan: Plan,
    work: BTreeMap<String, Work>,
    paused: Option<String>,
    #[serde(default)]
    agreements: BTreeMap<String, Agreement>,
    #[serde(default)]
    said: Vec<String>,
}

/// Why a saved team can't go on.
#[derive(Debug, thiserror::Error)]
pub(super) enum SavedError {
    #[error("its plan is not valid: {0}")]
    Plan(String),
    #[error("its tasks are not those of its plan")]
    Tasks,
}

impl TryFrom<SavedTeam> for Team {
    type Error = SavedError;

    fn try_from(saved: SavedTeam) -> Result<Self, SavedError> {
        let new = Self::new(saved.plan).map_err(|problems| {
            let lines: Vec<String> = problems.iter().map(ToString::to_string).collect();
            SavedError::Plan(lines.join("; "))
        })?;
        if !new.work.keys().eq(saved.work.keys()) {
            return Err(SavedError::Tasks);
        }
        Ok(Self {
            work: saved.work,
            paused: saved.paused,
            agreements: saved.agreements,
            said: saved.said,
            ..new
        })
    }
}
