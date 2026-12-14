//! Portable [`TaskCapsule`] schema (Ruvi ADR 0016).
//!
//! A capsule captures deterministic, provider-independent task state on disk
//! (at 0 LLM tokens) so any provider, driver, or external MCP client can
//! resume a task mid-flight after a quota limit or tool switch.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Current on-disk schema version of [`TaskCapsule`].
pub const CAPSULE_SCHEMA_VERSION: u32 = 1;
/// Maximum length of a task identifier, in bytes.
pub const MAX_TASK_ID_LEN: usize = 64;

/// Validation error for a [`TaskCapsule`] or task identifier.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CapsuleError {
    /// Task id is empty, too long, or contains unsafe path characters.
    #[error(
        "invalid task id `{0}`: use 1 to {MAX_TASK_ID_LEN} of a-z, 0-9, '-' and '_', starting with a letter or digit"
    )]
    InvalidTaskId(String),
    /// The capsule file declares an unsupported schema version.
    #[error("unsupported capsule schema version {0} (expected {CAPSULE_SCHEMA_VERSION})")]
    UnsupportedVersion(u32),
}

/// Checks a task id so it is safe as a filename on every OS.
pub fn validate_task_id(task_id: &str) -> Result<(), CapsuleError> {
    let valid = !task_id.is_empty()
        && task_id.len() <= MAX_TASK_ID_LEN
        && task_id
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && task_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'));
    if valid {
        Ok(())
    } else {
        Err(CapsuleError::InvalidTaskId(task_id.to_owned()))
    }
}

/// One repository attached to a task (many-to-many `Task <-> Repository`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachedRepo {
    /// Canonical repository identifier (stable key for `RepoCollective`).
    pub repo_id: String,
    /// Root path of the main repository checkout.
    pub root: PathBuf,
    /// Git tree hash when the task attached this repository.
    #[serde(default)]
    pub base_tree: Option<String>,
    /// Latest ephemeral Git tree hash recorded for this task in this repo.
    #[serde(default)]
    pub current_tree: Option<String>,
}

/// One deterministic progress item inside a [`TaskCapsule`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecklistItem {
    /// Short human-readable summary of the item.
    pub title: String,
    /// Whether this item has been completed and verified.
    pub done: bool,
}

/// Portable, deterministic task state persisted by `collective`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCapsule {
    /// On-disk schema version (must equal [`CAPSULE_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Unique task identifier.
    pub task_id: String,
    /// Original user goal for this task.
    pub goal: String,
    /// Explicit user constraints and invariants to preserve.
    #[serde(default)]
    pub constraints: Vec<String>,
    /// Repositories explicitly attached to this task by the user.
    #[serde(default)]
    pub attached_repos: Vec<AttachedRepo>,
    /// Active AST symbol pointers touched or under investigation.
    #[serde(default)]
    pub active_symbols: Vec<String>,
    /// Deterministic checklist of progress items.
    #[serde(default)]
    pub checklist: Vec<ChecklistItem>,
    /// Provider-specific session handles (`provider_id -> session_id`) so
    /// resuming on the same provider keeps KV-cache eligibility (ADR 0016).
    #[serde(default)]
    pub provider_sessions: BTreeMap<String, String>,
    /// Last update timestamp, in Unix epoch seconds.
    #[serde(default)]
    pub updated_at_epoch_secs: u64,
}

impl TaskCapsule {
    /// Creates a new v1 capsule for `task_id` and `goal`.
    pub fn new(task_id: impl Into<String>, goal: impl Into<String>) -> Result<Self, CapsuleError> {
        let task_id = task_id.into();
        validate_task_id(&task_id)?;
        Ok(Self {
            schema_version: CAPSULE_SCHEMA_VERSION,
            task_id,
            goal: goal.into(),
            constraints: Vec::new(),
            attached_repos: Vec::new(),
            active_symbols: Vec::new(),
            checklist: Vec::new(),
            provider_sessions: BTreeMap::new(),
            updated_at_epoch_secs: 0,
        })
    }

    /// Verifies that the capsule's task id and schema version are valid.
    pub fn validate(&self) -> Result<(), CapsuleError> {
        if self.schema_version != CAPSULE_SCHEMA_VERSION {
            return Err(CapsuleError::UnsupportedVersion(self.schema_version));
        }
        validate_task_id(&self.task_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_and_invalid_task_ids() {
        for ok in ["task-1", "a_b_0", "v0", &"x".repeat(MAX_TASK_ID_LEN)] {
            assert!(validate_task_id(ok).is_ok(), "{ok}");
        }
        let too_long = "x".repeat(MAX_TASK_ID_LEN + 1);
        for bad in ["", "-bad", "_bad", "Upper", "../escape", "a/b", &too_long] {
            assert!(validate_task_id(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn capsule_round_trip_and_version_check() {
        let mut capsule = TaskCapsule::new("harness-v0", "Bootstrap 4-crate workspace").unwrap();
        capsule.constraints.push("zero telemetry".to_owned());
        capsule
            .provider_sessions
            .insert("claude".to_owned(), "sess-42".to_owned());
        let json = serde_json::to_string(&capsule).unwrap();
        let decoded: TaskCapsule = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, capsule);
        assert!(decoded.validate().is_ok());

        let mut bad = decoded;
        bad.schema_version = CAPSULE_SCHEMA_VERSION + 1;
        assert_eq!(
            bad.validate(),
            Err(CapsuleError::UnsupportedVersion(CAPSULE_SCHEMA_VERSION + 1))
        );
    }
}
