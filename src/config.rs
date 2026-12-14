//! The plugin's settings: the `config` table of its `[[plugin]]` entry in
//! Ruvi's `config.toml`. Every key is optional; the defaults are documented
//! in the README.

use serde::Deserialize;
use serde_json::Value;

use crate::worktrees::Identity;

/// Default author and committer name of checkpoint commits.
pub const DEFAULT_CHECKPOINT_NAME: &str = "Ruvi harness";
/// Default author and committer email of checkpoint commits.
pub const DEFAULT_CHECKPOINT_EMAIL: &str = "ruvi-harness@localhost";
/// Default message of a checkpoint commit made without one.
pub const DEFAULT_CHECKPOINT_MESSAGE: &str = "Checkpoint";

/// The plugin's settings.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HarnessConfig {
    /// Author and committer name of checkpoint commits.
    pub checkpoint_name: String,
    /// Author and committer email of checkpoint commits.
    pub checkpoint_email: String,
    /// Message of a checkpoint commit made without one.
    pub checkpoint_message: String,
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            checkpoint_name: DEFAULT_CHECKPOINT_NAME.to_owned(),
            checkpoint_email: DEFAULT_CHECKPOINT_EMAIL.to_owned(),
            checkpoint_message: DEFAULT_CHECKPOINT_MESSAGE.to_owned(),
        }
    }
}

impl HarnessConfig {
    /// Reads the settings. A bad table (an unknown key, a wrong type) gives
    /// the defaults and the reason, so the plugin still works and the user
    /// learns what to fix.
    #[must_use]
    pub fn from_value(value: &Value) -> (Self, Option<String>) {
        if value.is_null() {
            return (Self::default(), None);
        }
        match Self::deserialize(value) {
            Ok(config) => (config, None),
            Err(err) => (Self::default(), Some(format!("config: {err}"))),
        }
    }

    /// Who checkpoint commits are made by.
    #[must_use]
    pub fn identity(&self) -> Identity {
        Identity {
            name: self.checkpoint_name.clone(),
            email: self.checkpoint_email.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn empty_or_missing_table_gives_the_defaults() {
        for value in [Value::Null, json!({})] {
            assert_eq!(
                HarnessConfig::from_value(&value),
                (HarnessConfig::default(), None)
            );
        }
    }

    #[test]
    fn keys_override_the_defaults_one_by_one() {
        let (config, problem) = HarnessConfig::from_value(&json!({ "checkpoint_name": "Rue" }));
        assert_eq!(problem, None);
        assert_eq!(config.checkpoint_name, "Rue");
        assert_eq!(config.checkpoint_email, DEFAULT_CHECKPOINT_EMAIL);
    }

    #[test]
    fn unknown_keys_and_wrong_types_are_reported_not_fatal() {
        for bad in [
            json!({ "checkpoint_nam": "x" }),
            json!({ "checkpoint_name": 1 }),
        ] {
            let (config, problem) = HarnessConfig::from_value(&bad);
            assert_eq!(config, HarnessConfig::default());
            assert!(problem.is_some_and(|p| p.starts_with("config: ")), "{bad}");
        }
    }
}
