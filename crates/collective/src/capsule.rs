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
/// Most paths [`TaskCapsule::changed_files`] names. The rest are counted.
pub const MAX_CHANGED_FILES: usize = 200;
/// Most symbols kept in [`TaskCapsule::active_symbols`]. The oldest go first.
pub const MAX_ACTIVE_SYMBOLS: usize = 100;
/// Most commands kept in [`TaskCapsule::checks`]. The oldest go first.
pub const MAX_CHECKS: usize = 20;

/// Most ids kept in [`TaskCapsule::notes`]. The oldest go first.
pub const MAX_NOTES: usize = 50;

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
    /// Latest ephemeral Git tree hash recorded for this task in this repo. Git
    /// may not have the tree itself.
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

/// How a build or test command of the task ended the last time it ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// The command, on one line.
    pub command: String,
    /// Whether it succeeded.
    pub passed: bool,
}

/// Deterministic per-turn delta applied to a [`TaskCapsule`] at 0 LLM tokens.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnUpdate {
    /// Provider id that executed the turn, if any.
    #[serde(default)]
    pub provider_id: Option<String>,
    /// Provider-specific session handle recorded for KV-cache resume.
    #[serde(default)]
    pub provider_session_id: Option<String>,
    /// Latest ephemeral Git tree hash per canonical `repo_id`.
    #[serde(default)]
    pub repo_trees: BTreeMap<String, String>,
    /// AST symbol pointers touched during this turn.
    #[serde(default)]
    pub touched_symbols: Vec<String>,
    /// Every path the task has changed so far, or `None` when not known.
    #[serde(default)]
    pub changed_files: Option<Vec<String>>,
    /// The build and test commands of this turn, in the order they ended.
    #[serde(default)]
    pub checks: Vec<Check>,
    /// The ids of the notes that the task has now, oldest first, or `None`
    /// when not known.
    #[serde(default)]
    pub notes: Option<Vec<String>>,
    /// Verified build/test outcomes and pitfalls observed during this turn.
    #[serde(default)]
    pub verification_notes: Vec<String>,
    /// Checklist item titles completed on this turn.
    #[serde(default)]
    pub completed_items: Vec<String>,
    /// Update timestamp, in Unix epoch seconds.
    #[serde(default)]
    pub updated_at_epoch_secs: u64,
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
    /// Paths the task has changed, up to [`MAX_CHANGED_FILES`].
    #[serde(default)]
    pub changed_files: Vec<String>,
    /// How many more paths it has changed.
    #[serde(default)]
    pub more_changed_files: usize,
    /// How each build and test command ended last, the newest at the end.
    #[serde(default)]
    pub checks: Vec<Check>,
    /// The ids of the notes that its agents wrote. What they say is only in
    /// the memory, so that a note that is deleted is gone.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Deterministic checklist of progress items.
    #[serde(default)]
    pub checklist: Vec<ChecklistItem>,
    /// Provider-specific session handles (`provider_id -> session_id`) so
    /// resuming on the same provider keeps KV-cache eligibility (ADR 0016).
    #[serde(default)]
    pub provider_sessions: BTreeMap<String, String>,
    /// Number of deterministic turns recorded in this capsule.
    #[serde(default)]
    pub turn_count: u64,
    /// Verified build/test results and Blackboard pitfalls captured cleanly.
    #[serde(default)]
    pub verification_notes: Vec<String>,
    /// Provider currently active for this task, if any.
    #[serde(default)]
    pub active_provider: Option<String>,
    /// Reason this task is paused (e.g. `QuotaExhausted` details), if frozen.
    #[serde(default)]
    pub paused_reason: Option<String>,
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
            changed_files: Vec::new(),
            more_changed_files: 0,
            checks: Vec::new(),
            notes: Vec::new(),
            checklist: Vec::new(),
            provider_sessions: BTreeMap::new(),
            turn_count: 0,
            verification_notes: Vec::new(),
            active_provider: None,
            paused_reason: None,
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

    /// Applies one deterministic turn delta at 0 LLM tokens, incrementing
    /// `turn_count`, updating tree hashes, active symbols, verification notes,
    /// completed checklist items, and provider session handles.
    pub fn apply_turn_update(&mut self, update: &TurnUpdate) {
        self.turn_count = self.turn_count.saturating_add(1);
        self.paused_reason = None;
        if let Some(provider) = &update.provider_id {
            self.active_provider = Some(provider.clone());
            if let Some(session_id) = &update.provider_session_id {
                self.provider_sessions
                    .insert(provider.clone(), session_id.clone());
            }
        }
        for (repo_id, tree_hash) in &update.repo_trees {
            if let Some(repo) = self
                .attached_repos
                .iter_mut()
                .find(|r| r.repo_id == *repo_id)
            {
                if repo.base_tree.is_none() {
                    repo.base_tree = Some(tree_hash.clone());
                }
                repo.current_tree = Some(tree_hash.clone());
            }
        }
        if let Some(files) = &update.changed_files {
            let named = files.len().min(MAX_CHANGED_FILES);
            self.changed_files = files[..named].to_vec();
            self.more_changed_files = files.len() - named;
        }
        for check in &update.checks {
            self.checks.retain(|old| old.command != check.command);
            self.checks.push(check.clone());
        }
        drop_oldest(&mut self.checks, MAX_CHECKS);
        if let Some(notes) = &update.notes {
            self.set_notes(notes.clone());
        }
        push_unique(&mut self.active_symbols, &update.touched_symbols);
        drop_oldest(&mut self.active_symbols, MAX_ACTIVE_SYMBOLS);
        push_unique(&mut self.verification_notes, &update.verification_notes);
        for title in &update.completed_items {
            for item in &mut self.checklist {
                if item.title == *title {
                    item.done = true;
                }
            }
        }
        if update.updated_at_epoch_secs > 0 {
            self.updated_at_epoch_secs = update.updated_at_epoch_secs;
        }
    }

    /// The task has the notes with these ids, oldest first.
    pub fn set_notes(&mut self, ids: Vec<String>) {
        self.notes = ids;
        drop_oldest(&mut self.notes, MAX_NOTES);
    }

    /// Freezes task state on disk when an agent hits quota/rate limits without
    /// discarding provider session handles, symbols, or tree snapshots.
    pub fn freeze_for_quota(&mut self, reason: impl Into<String>, now_epoch_secs: u64) {
        self.paused_reason = Some(reason.into());
        if now_epoch_secs > 0 {
            self.updated_at_epoch_secs = now_epoch_secs;
        }
    }

    /// Clears `paused_reason`, optionally switches `active_provider`, and
    /// returns the matching provider session handle when resuming on a provider
    /// already present in `provider_sessions` (preserving KV-cache eligibility).
    pub fn resume_handoff(&mut self, next_provider: Option<&str>) -> Option<&str> {
        self.paused_reason = None;
        if let Some(provider) = next_provider {
            self.active_provider = Some(provider.to_owned());
        }
        self.active_provider
            .as_deref()
            .and_then(|provider| self.provider_sessions.get(provider).map(String::as_str))
    }
}

fn drop_oldest<T>(items: &mut Vec<T>, most: usize) {
    items.drain(..items.len().saturating_sub(most));
}

fn push_unique(dst: &mut Vec<String>, items: &[String]) {
    for item in items {
        if !item.is_empty() && !dst.iter().any(|existing| existing == item) {
            dst.push(item.clone());
        }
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

    #[test]
    fn backwards_compatible_deserialization_without_new_v04_fields() {
        let legacy_json = r#"{
            "schema_version": 1,
            "task_id": "legacy-1",
            "goal": "Old format capsule",
            "constraints": ["no-net"]
        }"#;
        let decoded: TaskCapsule = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(decoded.turn_count, 0);
        assert_eq!(decoded.verification_notes, Vec::<String>::new());
        assert_eq!(decoded.active_provider, None);
        assert_eq!(decoded.paused_reason, None);
        assert!(decoded.validate().is_ok());
    }

    #[test]
    fn turn_update_quota_freeze_and_resume_preserve_handoff_state() {
        let mut capsule = TaskCapsule::new("task-9", "Ship backend adapter").unwrap();
        capsule.attached_repos.push(AttachedRepo {
            repo_id: "ruvi-1234".to_owned(),
            root: PathBuf::from("/repo"),
            base_tree: None,
            current_tree: None,
        });
        capsule.checklist.push(ChecklistItem {
            title: "Wire ACP backend".to_owned(),
            done: false,
        });

        let update = TurnUpdate {
            provider_id: Some("claude".to_owned()),
            provider_session_id: Some("sess-claude-1".to_owned()),
            repo_trees: BTreeMap::from([("ruvi-1234".to_owned(), "tree-aaa".to_owned())]),
            touched_symbols: vec!["backend::acp".to_owned(), "backend::acp".to_owned()],
            verification_notes: vec!["cargo check: ok".to_owned()],
            completed_items: vec!["Wire ACP backend".to_owned()],
            updated_at_epoch_secs: 1_700_000_001,
            ..TurnUpdate::default()
        };
        capsule.apply_turn_update(&update);
        assert_eq!(capsule.turn_count, 1);
        assert_eq!(
            capsule.attached_repos[0].base_tree.as_deref(),
            Some("tree-aaa")
        );
        assert_eq!(
            capsule.attached_repos[0].current_tree.as_deref(),
            Some("tree-aaa")
        );
        assert_eq!(capsule.active_symbols, vec!["backend::acp"]);
        assert!(capsule.checklist[0].done);

        capsule.freeze_for_quota("HTTP 429 rate limit", 1_700_000_050);
        assert_eq!(
            capsule.paused_reason.as_deref(),
            Some("HTTP 429 rate limit")
        );
        assert_eq!(
            capsule.resume_handoff(Some("claude")),
            Some("sess-claude-1")
        );
        assert_eq!(capsule.paused_reason, None);

        // Cross-provider handoff keeps old provider session saved but returns None for the new one.
        assert_eq!(capsule.resume_handoff(Some("opencode")), None);
        assert_eq!(
            capsule.provider_sessions.get("claude").map(String::as_str),
            Some("sess-claude-1")
        );
    }

    #[test]
    fn a_turn_replaces_the_files_and_keeps_the_last_result_of_each_command() {
        let check = |command: &str, passed| Check {
            command: command.to_owned(),
            passed,
        };
        let mut capsule = TaskCapsule::new("task-1", "Fix the counter").unwrap();
        capsule.apply_turn_update(&TurnUpdate {
            changed_files: Some(vec!["a.rs".to_owned(), "b.rs".to_owned()]),
            checks: vec![check("cargo test", false), check("cargo check", true)],
            ..TurnUpdate::default()
        });
        capsule.apply_turn_update(&TurnUpdate {
            changed_files: Some(vec!["b.rs".to_owned()]),
            checks: vec![check("cargo test", true)],
            ..TurnUpdate::default()
        });
        assert_eq!(capsule.changed_files, ["b.rs"]);
        assert_eq!(
            capsule.checks,
            [check("cargo check", true), check("cargo test", true)]
        );
        // One that could not look says nothing about the files.
        capsule.apply_turn_update(&TurnUpdate::default());
        assert_eq!(capsule.changed_files, ["b.rs"]);
    }

    #[test]
    fn a_capsule_stays_small() {
        let names = |count: usize| (0..count).map(|n| format!("n{n}")).collect::<Vec<_>>();
        let mut capsule = TaskCapsule::new("task-1", "Rename all").unwrap();
        capsule.apply_turn_update(&TurnUpdate {
            changed_files: Some(names(MAX_CHANGED_FILES + 3)),
            touched_symbols: names(MAX_ACTIVE_SYMBOLS + 1),
            notes: Some(names(MAX_NOTES + 1)),
            checks: names(MAX_CHECKS + 1)
                .into_iter()
                .map(|command| Check {
                    command,
                    passed: true,
                })
                .collect(),
            ..TurnUpdate::default()
        });
        assert_eq!(capsule.changed_files.len(), MAX_CHANGED_FILES);
        assert_eq!(capsule.more_changed_files, 3);
        assert_eq!(capsule.active_symbols.len(), MAX_ACTIVE_SYMBOLS);
        assert_eq!(capsule.active_symbols[0], "n1");
        assert_eq!(capsule.notes.len(), MAX_NOTES);
        assert_eq!(capsule.notes[0], "n1");
        assert_eq!(capsule.checks.len(), MAX_CHECKS);
        assert_eq!(capsule.checks[0].command, "n1");
    }
}
