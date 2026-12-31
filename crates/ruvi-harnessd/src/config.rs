//! Harness settings: defaults and deserialization for the plugin/daemon
//! configuration table (`[plugin.ruvi-harness.config]` for `ruvi-harness` inside
//! `~/.config/ruvi/config.toml`). Every key is optional.

use std::collections::BTreeMap;

use collective::team::AccessLimits;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::chats::DEFAULT_SAVED_CHATS_DAYS;
use crate::config_agents::AgentConfig;
pub use crate::config_home::{HomeConfig, KeysConfig, TeamKeys};
pub use crate::config_memory::MemoryConfig;
use crate::config_tools::ToolConfig;

use crate::quotas::{
    DEFAULT_MAX_DISK_BYTES, DEFAULT_MAX_GLOBAL_AGENTS, DEFAULT_MAX_GLOBAL_COMMANDS,
    DEFAULT_MAX_GLOBAL_SMALL_COMMANDS, DEFAULT_MAX_SESSION_COST_MICROS, DEFAULT_MAX_SESSION_TOKENS,
    GlobalQuotas,
};
use crate::worktrees::{DEFAULT_MAX_FINISHED_WORKTREES, Identity};

/// Default days the code map remembers the commit seen last.
pub const DEFAULT_CODE_MAP_DAYS: u32 = 30;
/// Default author and committer name of checkpoint commits.
pub const DEFAULT_CHECKPOINT_NAME: &str = "Ruvi harness";
/// Default author and committer email of checkpoint commits.
pub const DEFAULT_CHECKPOINT_EMAIL: &str = "ruvi-harness@localhost";
/// Default message of a checkpoint commit made without one.
pub const DEFAULT_CHECKPOINT_MESSAGE: &str = "Checkpoint";

/// Default most functions one mutation run breaks.
pub const DEFAULT_MAX_MUTATED_FUNCTIONS: usize = 10;
/// Default [`HarnessConfig::max_search_tokens`].
pub const DEFAULT_MAX_SEARCH_TOKENS: usize = 20_000;

/// Default most sensitive values of a worktree's `.env` an agent starts with.
pub const DEFAULT_MAX_ENV_SECRETS: usize = 1000;

/// Default most requests for access of one agent that wait at once.
pub const DEFAULT_ACCESS_WAITING: usize = 1;
/// Default most requests for access that reach the user for one task.
pub const DEFAULT_ACCESS_EACH_TASK: usize = 3;

/// After how many failed tests the user may choose to be told, by default.
pub const DEFAULT_NOTIFY_AFTER_TRIES: [usize; 4] = [1, 2, 3, 4];
/// Most of these choices: they are on one line.
const MAX_NOTIFY_CHOICES: usize = 10;
/// Largest of them.
const MAX_NOTIFY_TRIES: usize = 99;

/// Reads the choices, from the fewest tries to the most.
fn tries<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<usize>, D::Error> {
    let mut tries = Vec::<usize>::deserialize(deserializer)?;
    tries.sort_unstable();
    tries.dedup();
    let fit = tries.iter().all(|n| (1..=MAX_NOTIFY_TRIES).contains(n));
    if tries.is_empty() || tries.len() > MAX_NOTIFY_CHOICES || !fit {
        return Err(D::Error::custom(format!(
            "notify_after_tries takes 1 to {MAX_NOTIFY_CHOICES} numbers from 1 to {MAX_NOTIFY_TRIES}"
        )));
    }
    Ok(tries)
}

/// Reads how many places there are. With none, a review would wait for one
/// for ever.
fn places<'de, D: Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
    match usize::deserialize(deserializer)? {
        0 => Err(D::Error::custom(
            "max_global_commands and max_global_small_commands must be at least 1",
        )),
        places => Ok(places),
    }
}

/// Post-turn write application policy configured in trusted user config
/// (`docs/decisions/0001-opt-in-write-policy.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritePolicy {
    /// Isolated worktree per agent; main checkout updated only after review
    /// acceptance or explicit `git merge`.
    #[default]
    Review,
    /// Reserved (not wired to turns yet; rejected at daemon startup):
    /// isolated worktree per agent; daemon creates a backup checkpoint and
    /// automatically applies conflict-free diffs without interactive review.
    AutoApply,
    /// Reserved (not wired to turns yet; rejected at daemon startup):
    /// single-agent edits target the main checkout directly, automatically
    /// promoting concurrent agents into isolated worktrees whenever 2 or more
    /// agents share a repository.
    Direct,
}

impl WritePolicy {
    /// Reports whether an agent on a repository with
    /// `active_agents_on_repo` concurrent agents must use an isolated Git
    /// worktree.
    #[must_use]
    pub const fn requires_worktree(self, active_agents_on_repo: usize) -> bool {
        match self {
            Self::Review | Self::AutoApply => true,
            Self::Direct => active_agents_on_repo > 1,
        }
    }
}

/// Policy controlling what happens when an agent hits a quota or rate limit
/// (`QuotaExhausted`, Ruvi ADR 0016).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnQuotaExhausted {
    /// Freeze the capsule/worktree and prompt the user before retrying or
    /// switching providers (default; never silently spends tokens elsewhere).
    #[default]
    Ask,
    /// Reserved (not wired to turns yet; rejected at daemon startup):
    /// freeze and advise waiting until the provider reset timer elapses.
    Wait,
    /// Reserved (not wired to turns yet; rejected at daemon startup):
    /// automatically suggest or route handoff to the next configured fallback
    /// agent in `fallback_agents`.
    Fallback,
}

/// Trusted harness settings owned by `ruvi-harnessd`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HarnessConfig {
    /// Author and committer name of checkpoint commits.
    pub checkpoint_name: String,
    /// Author and committer email of checkpoint commits.
    pub checkpoint_email: String,
    /// Message of a checkpoint commit made without one.
    pub checkpoint_message: String,
    /// Opt-in post-turn write policy (`review`, `auto_apply`, or `direct`).
    pub write_policy: WritePolicy,
    /// Action taken on `QuotaExhausted` (`ask`, `wait`, or `fallback`).
    pub on_quota_exhausted: OnQuotaExhausted,
    /// Ordered fallback agent ids allowed when `on_quota_exhausted = "fallback"`.
    pub fallback_agents: Vec<String>,
    /// Global maximum concurrent agents across all projects and clients.
    pub max_global_agents: usize,
    /// Global maximum concurrent builds and tests across all projects. More
    /// wait for their turn.
    #[serde(deserialize_with = "places")]
    pub max_global_commands: usize,
    /// Global maximum concurrent small commands across all projects.
    #[serde(deserialize_with = "places")]
    pub max_global_small_commands: usize,
    /// Aggregate disk budget across worktrees and caches, in bytes.
    pub max_disk_bytes: u64,
    /// Aggregate session token budget before tripping the circuit breaker.
    pub max_session_tokens: u64,
    /// Aggregate session cost budget in USD microdollars.
    pub max_session_cost_micros: u64,
    /// Finished worktrees kept per repository; `0` keeps none.
    pub max_finished_worktrees: usize,
    /// Most changed functions one mutation run breaks. Each costs a build.
    pub max_mutated_functions: usize,
    /// About how many tokens of a change one search for problems reads
    /// (harness decision `0135`).
    pub max_search_tokens: usize,
    /// Most sensitive values a worktree's `.env` may have. Above it the agent
    /// is not started, as the secret check's memory grows with each one.
    pub max_env_secrets: usize,
    /// Requests for access of one agent that may wait for the user at once
    /// (harness decision `0102`). With `0` none reaches them.
    pub access_waiting: usize,
    /// Requests for access that may reach the user for one task of a team,
    /// or for one message in a chat.
    pub access_each_task: usize,
    /// Days a chat is kept after its last use. `0` deletes it when its agent
    /// ends (harness decision `0024`). An idle team is kept as long, and with
    /// `0` none is written to disk (`0033`).
    pub saved_chats_days: u32,
    /// Days the code map remembers which commit the user saw last. `0`
    /// saves no commit (harness decision `0115`).
    pub code_map_days: u32,
    /// Has the agent explain its work on the map of each review, for tokens
    /// (`docs/walkthrough-design.md` §5).
    pub explain_reviews: bool,
    /// Whether agents keep what they find out about a project (decision
    /// `0103`).
    pub memory: MemoryConfig,
    /// Gives agents `propose_team` (harness decision `0031`). Off until a whole team was tried (`0038`).
    pub teams: bool,
    /// After how many failed tests of a task the user may choose to be told
    /// (harness decision `0097`).
    #[serde(deserialize_with = "tries")]
    pub notify_after_tries: Vec<usize>,
    /// The user's own rules, told to every agent at the start of a
    /// conversation (harness decision `0090`).
    pub rules: String,
    /// Agents `agent/start` can launch, by id
    /// (`[plugin.ruvi-harness.config.agents.<id>]`, harness ADR `0006`).
    pub agents: BTreeMap<String, AgentConfig>,
    /// Tools that agents get besides the harness's own, by id
    /// (`[plugin.ruvi-harness.config.tools.<id>]`, harness ADR `0114`).
    pub tools: BTreeMap<String, ToolConfig>,
    /// The home tab's logo animation (harness ADR `0022`).
    pub home: HomeConfig,
    /// Keys of the home tab and of the chat's text box.
    pub keys: KeysConfig,
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            checkpoint_name: DEFAULT_CHECKPOINT_NAME.to_owned(),
            checkpoint_email: DEFAULT_CHECKPOINT_EMAIL.to_owned(),
            checkpoint_message: DEFAULT_CHECKPOINT_MESSAGE.to_owned(),
            write_policy: WritePolicy::default(),
            on_quota_exhausted: OnQuotaExhausted::default(),
            fallback_agents: Vec::new(),
            max_global_agents: DEFAULT_MAX_GLOBAL_AGENTS,
            max_global_commands: DEFAULT_MAX_GLOBAL_COMMANDS,
            max_global_small_commands: DEFAULT_MAX_GLOBAL_SMALL_COMMANDS,
            max_disk_bytes: DEFAULT_MAX_DISK_BYTES,
            max_session_tokens: DEFAULT_MAX_SESSION_TOKENS,
            max_session_cost_micros: DEFAULT_MAX_SESSION_COST_MICROS,
            max_finished_worktrees: DEFAULT_MAX_FINISHED_WORKTREES,
            max_mutated_functions: DEFAULT_MAX_MUTATED_FUNCTIONS,
            max_search_tokens: DEFAULT_MAX_SEARCH_TOKENS,
            max_env_secrets: DEFAULT_MAX_ENV_SECRETS,
            access_waiting: DEFAULT_ACCESS_WAITING,
            access_each_task: DEFAULT_ACCESS_EACH_TASK,
            saved_chats_days: DEFAULT_SAVED_CHATS_DAYS,
            code_map_days: DEFAULT_CODE_MAP_DAYS,
            explain_reviews: true,
            memory: MemoryConfig::default(),
            teams: false,
            notify_after_tries: DEFAULT_NOTIFY_AFTER_TRIES.to_vec(),
            rules: String::new(),
            agents: BTreeMap::new(),
            tools: BTreeMap::new(),
            home: HomeConfig::default(),
            keys: KeysConfig::default(),
        }
    }
}

impl HarnessConfig {
    /// Reads settings from a JSON value. A bad table (unknown key or wrong
    /// type) returns defaults plus the error reason.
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

    /// Identity used when making checkpoint commits.
    #[must_use]
    pub fn identity(&self) -> Identity {
        Identity {
            name: self.checkpoint_name.clone(),
            email: self.checkpoint_email.clone(),
        }
    }

    /// How many requests for access reach the user.
    #[must_use]
    pub const fn access_limits(&self) -> AccessLimits {
        AccessLimits {
            waiting: self.access_waiting,
            each_task: self.access_each_task,
        }
    }

    /// Cross-project global quota limits derived from this config.
    #[must_use]
    pub const fn global_quotas(&self) -> GlobalQuotas {
        GlobalQuotas {
            max_global_agents: self.max_global_agents,
            max_global_commands: self.max_global_commands,
            max_global_small_commands: self.max_global_small_commands,
            max_disk_bytes: self.max_disk_bytes,
            max_session_tokens: self.max_session_tokens,
            max_session_cost_micros: self.max_session_cost_micros,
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
        let (config, problem) = HarnessConfig::from_value(&json!({
            "checkpoint_name": "Rue",
            "write_policy": "auto_apply",
            "on_quota_exhausted": "fallback",
            "fallback_agents": ["opencode", "claude"],
            "max_global_agents": 8,
            "max_finished_worktrees": 3,
            "saved_chats_days": 7,
            "access_waiting": 2,
            "access_each_task": 5,
            "explain_reviews": false,
            "memory": { "off_in": ["/p/secret"] },
            "notify_after_tries": [5, 2, 5],
        }));
        assert_eq!(problem, None);
        assert_eq!(config.checkpoint_name, "Rue");
        assert_eq!(config.checkpoint_email, DEFAULT_CHECKPOINT_EMAIL);
        assert_eq!(config.write_policy, WritePolicy::AutoApply);
        assert_eq!(config.on_quota_exhausted, OnQuotaExhausted::Fallback);
        assert_eq!(config.fallback_agents, ["opencode", "claude"]);
        assert_eq!(config.global_quotas().max_global_agents, 8);
        assert_eq!(config.max_finished_worktrees, 3);
        assert_eq!(config.saved_chats_days, 7);
        let limits = config.access_limits();
        assert_eq!((limits.waiting, limits.each_task), (2, 5));
        assert!(!config.explain_reviews);
        assert!(config.memory.on);
        assert_eq!(config.memory.off_in, ["/p/secret"]);
        assert_eq!(config.notify_after_tries, [2, 5]);
    }

    #[test]
    fn direct_write_policy_requires_worktree_only_for_multiple_concurrent_agents() {
        assert!(WritePolicy::Review.requires_worktree(1));
        assert!(WritePolicy::AutoApply.requires_worktree(1));
        assert!(!WritePolicy::Direct.requires_worktree(0));
        assert!(!WritePolicy::Direct.requires_worktree(1));
        assert!(WritePolicy::Direct.requires_worktree(2));
    }

    #[test]
    fn unknown_keys_and_wrong_types_are_reported_not_fatal() {
        for bad in [
            json!({ "checkpoint_nam": "x" }),
            json!({ "checkpoint_name": 1 }),
            json!({ "write_policy": "unsafe_everything" }),
            json!({ "notify_after_tries": [] }),
            json!({ "notify_after_tries": [0] }),
            json!({ "max_global_commands": 0 }),
            json!({ "max_global_small_commands": 0 }),
        ] {
            let (config, problem) = HarnessConfig::from_value(&bad);
            assert_eq!(config, HarnessConfig::default());
            assert!(problem.is_some_and(|p| p.starts_with("config: ")), "{bad}");
        }
    }
}
