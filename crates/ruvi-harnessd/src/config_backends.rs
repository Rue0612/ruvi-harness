//! The launch settings of one agent: how `agent/start` runs it in Zone A
//! (harness ADR `0003`), once its `[plugin.ruvi-harness.config.agents.<id>]`
//! table is resolved (see [`crate::config_agents`], harness ADR `0006`).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use ruvi_harness_sandbox::EgressHost;
use serde::{Deserialize, Serialize};

use crate::backend::permission::DEFAULT_PERMISSION_TIMEOUT;
use crate::backend::{BackendKind, DEFAULT_TURN_TIMEOUT};
use crate::config_sign_in::{SignInConfig, parse_hosts};
use crate::spend::SpendCap;
use crate::trusted_config::HOME_ENV;

/// Prefix of a config path relative to the user's home directory.
pub(crate) const HOME_PREFIX: &str = "~/";
/// Environment variables the harness sets itself in Zone A.
const RESERVED_ENV: &[&str] = &[
    "HOME",
    "PATH",
    "TMPDIR",
    "GIT_CONFIG_GLOBAL",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "http_proxy",
    "https_proxy",
];

/// One agent backend the daemon can start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendConfig {
    /// Protocol spoken on stdio. Only `"driver"` starts (harness ADR `0017`).
    pub kind: BackendKind,
    /// Program and arguments, run inside Zone A. A leading `~/` means the
    /// home directory.
    pub command: Vec<String>,
    /// Sites the user lets the agent and its sign-in reach (port 443).
    #[serde(default)]
    pub sites: Vec<String>,
    /// Sites the driver says the agent can't work without. They open nothing.
    #[serde(skip)]
    pub needed_sites: Vec<String>,
    /// Plain environment variables for the agent. The agent can read them, so
    /// they never hold secrets (use `inject`).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Directory of the provider's program that Ruvi installed (harness ADR
    /// `0059`). Never written by the user.
    #[serde(skip)]
    pub program_dir: Option<PathBuf>,
    /// Files the driver fixes in the agent's private home, read-only and the same for every
    /// agent (harness ADR `0028`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub home_fixed: Vec<FixedFile>,
    /// How the agents' own login is made and kept, from the driver (harness
    /// ADR `0058`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<SignInConfig>,
    /// Directories in that home the agent may write, relative and without
    /// `..`. The rest of the home is read-only (harness ADR `0016`).
    #[serde(default)]
    pub home_writable: Vec<String>,
    /// Headers the proxy adds for a host, read from a file at start. Each
    /// `host` must also be in `sites`.
    #[serde(default)]
    pub inject: Vec<InjectHeader>,
    /// Wall-clock limit of one prompt turn, in seconds.
    #[serde(default = "default_turn_timeout_secs")]
    pub turn_timeout_secs: u64,
    /// How long to wait for your answer when the agent asks to run a tool,
    /// in seconds; no answer in time denies the tool (harness ADR `0004`).
    #[serde(default = "default_permission_timeout_secs")]
    pub permission_timeout_secs: u64,
    /// Most tokens one running agent may spend (harness ADR `0008`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_session_tokens: Option<u64>,
    /// Most one running agent may spend, in USD microdollars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_session_cost_micros: Option<u64>,
}

/// A file the daemon writes in the agent's private home, with the text the
/// driver gives in its `[driver]` table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedFile {
    /// Path inside the agent's home, relative and without `..`.
    pub target: String,
    /// The whole content.
    pub text: String,
}

/// A header the egress proxy injects, so the agent never holds the value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InjectHeader {
    /// Credential host (harness ADR `0002`).
    pub host: String,
    /// Header name, such as `x-api-key`.
    pub header: String,
    /// File holding the header value (a leading `~/` means the home
    /// directory); surrounding whitespace is trimmed.
    pub value_file: String,
}

pub(crate) const fn default_turn_timeout_secs() -> u64 {
    DEFAULT_TURN_TIMEOUT.as_secs()
}

pub(crate) const fn default_permission_timeout_secs() -> u64 {
    DEFAULT_PERMISSION_TIMEOUT.as_secs()
}

/// Why a backend table cannot be used.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum BackendConfigError {
    /// `command` is empty.
    #[error("agent `{0}`: `command` is empty")]
    EmptyCommand(String),
    /// A site is not a valid public host name.
    #[error("agent `{id}`: site `{host}`: {reason}")]
    BadHost {
        /// Backend id.
        id: String,
        /// Offending host.
        host: String,
        /// Parser explanation.
        reason: String,
    },
    /// An injected header names a host missing from `sites`.
    #[error("agent `{id}`: inject host `{host}` is not in `sites`")]
    InjectHostNotAllowed {
        /// Backend id.
        id: String,
        /// Offending host.
        host: String,
    },
    /// A home file target or writable directory is absolute or leaves the
    /// home directory.
    #[error("agent `{id}`: home path `{target}` must be relative, without `..`")]
    BadTarget {
        /// Backend id.
        id: String,
        /// Offending path.
        target: String,
    },
    /// The login or another fixed file is where the driver fixes one.
    #[error("agent `{id}`: home file `{target}` would replace one its driver fixes")]
    ReplacedFixedFile {
        /// Backend id.
        id: String,
        /// Offending target.
        target: String,
    },
    /// A writable directory holds a home file, or is one.
    #[error("agent `{id}`: `home_writable` cannot have `{dir}`: `{target}` is a home file")]
    WritableHomeFile {
        /// Backend id.
        id: String,
        /// Offending directory.
        dir: String,
        /// The home file.
        target: String,
    },
    /// `env` sets a variable the harness owns.
    #[error("agent `{id}`: `env` cannot set `{key}` (the harness sets it)")]
    ReservedEnv {
        /// Backend id.
        id: String,
        /// Offending key.
        key: String,
    },
    /// A timeout (named second) is zero.
    #[error("agent `{0}`: `{1}` must be at least 1")]
    ZeroTimeout(String, &'static str),
}

impl BackendConfig {
    /// The cap on each agent started from this table.
    #[must_use]
    pub const fn spend_cap(&self) -> SpendCap {
        SpendCap {
            tokens: self.max_session_tokens,
            cost_micros: self.max_session_cost_micros,
        }
    }

    /// Checks the table before any process starts.
    pub fn validate(&self, id: &str) -> Result<(), BackendConfigError> {
        if self.command.is_empty() {
            return Err(BackendConfigError::EmptyCommand(id.to_owned()));
        }
        if self.turn_timeout_secs == 0 {
            return Err(BackendConfigError::ZeroTimeout(
                id.to_owned(),
                "turn_timeout_secs",
            ));
        }
        if self.permission_timeout_secs == 0 {
            return Err(BackendConfigError::ZeroTimeout(
                id.to_owned(),
                "permission_timeout_secs",
            ));
        }
        self.parsed_sites(id)?;
        parse_hosts(id, &self.needed_sites)?;
        if let Some(inject) = self.inject.iter().find(|i| !self.sites.contains(&i.host)) {
            return Err(BackendConfigError::InjectHostNotAllowed {
                id: id.to_owned(),
                host: inject.host.clone(),
            });
        }
        self.validate_home(id)?;
        self.validate_sign_in(id)?;
        if let Some(key) = self.env.keys().find(|k| RESERVED_ENV.contains(&k.as_str())) {
            return Err(BackendConfigError::ReservedEnv {
                id: id.to_owned(),
                key: key.clone(),
            });
        }
        Ok(())
    }

    /// The writable directory right around `target`, if any.
    pub(crate) fn writable_dir_of(&self, target: &str) -> Option<&String> {
        let parent = Path::new(target).parent()?;
        self.home_writable
            .iter()
            .find(|dir| Path::new(dir) == parent)
    }

    /// Checks that the home's paths stay in it and that the agent can change
    /// no home file.
    fn validate_home(&self, id: &str) -> Result<(), BackendConfigError> {
        let login = self.sign_in.as_ref().map(|sign_in| &sign_in.target);
        let fixed = || self.home_fixed.iter().map(|file| &file.target);
        if let Some(target) = login
            .into_iter()
            .chain(fixed())
            .chain(&self.home_writable)
            .find(|path| !is_plain_relative(path))
        {
            return Err(BackendConfigError::BadTarget {
                id: id.to_owned(),
                target: target.clone(),
            });
        }
        let held = login.map(|target| (target, None));
        let covered = fixed().map(|target| (target, self.writable_dir_of(target)));
        for (target, around) in held.into_iter().chain(covered) {
            // A fixed file is mounted read-only over the directory around it.
            // Further down, the agent could move what is between them.
            let writable = |dir: &&String| overlap(dir, target) && Some(*dir) != around;
            if let Some(dir) = self.home_writable.iter().find(writable) {
                return Err(BackendConfigError::WritableHomeFile {
                    id: id.to_owned(),
                    dir: dir.clone(),
                    target: target.clone(),
                });
            }
        }
        for (index, file) in fixed().enumerate() {
            let mut others = login.into_iter().chain(fixed().skip(index + 1));
            if let Some(target) = others.find(|other| overlap(other, file)) {
                return Err(BackendConfigError::ReplacedFixedFile {
                    id: id.to_owned(),
                    target: target.clone(),
                });
            }
        }
        Ok(())
    }

    /// The sites, parsed.
    pub fn parsed_sites(&self, id: &str) -> Result<Vec<EgressHost>, BackendConfigError> {
        parse_hosts(id, &self.sites)
    }
}

/// Expands a leading `~/` to `$HOME`; other paths are returned unchanged.
#[must_use]
pub fn expand_home(raw: &str) -> PathBuf {
    match (raw.strip_prefix(HOME_PREFIX), std::env::var_os(HOME_ENV)) {
        (Some(rest), Some(home)) if !home.is_empty() => Path::new(&home).join(rest),
        _ => PathBuf::from(raw),
    }
}

/// Whether one of two paths in the home is the other, or inside it.
fn overlap(one: &str, other: &str) -> bool {
    let (one, other) = (Path::new(one), Path::new(other));
    one.starts_with(other) || other.starts_with(one)
}

fn is_plain_relative(target: &str) -> bool {
    let path = Path::new(target);
    !target.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

#[cfg(test)]
#[path = "config_backends_tests.rs"]
mod tests;
