//! Agents in trusted config: `[plugin.ruvi-harness.config.agents.<id>]`
//! tables (harness ADRs `0003` and `0006`).
//!
//! An agent either names a driver it builds itself (`command`) or a driver
//! release (`url` and `version`) that Ruvi installs as a plugin sidecar (Ruvi
//! decision 0025). For the second, the daemon finds the executable Ruvi
//! installed and fills the settings the user left out from the driver's own
//! `[driver]` defaults, then checks the result like any agent.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backend::BackendKind;
use crate::config_backends::{
    BackendConfig, BackendConfigError, FixedFile, InjectHeader, default_permission_timeout_secs,
    default_turn_timeout_secs,
};
use crate::config_program::installed_program;
use crate::config_sign_in::SignInConfig;
use crate::trusted_config::HARNESS_PLUGIN_NAME;

/// Directory under Ruvi's data home holding every plugin's sidecars.
pub const SIDECARS_DIR: &str = "plugin-sidecars";
/// File Ruvi writes in an installed sidecar, naming its URL and executable.
pub(crate) const INSTALLED_FILE: &str = "installed.toml";
/// Directory of an installed sidecar holding its executable.
pub(crate) const BIN_DIR: &str = "bin";
/// Directory of an installed sidecar holding its source at the release.
const SOURCE_DIR: &str = "source";
/// Manifest at the root of a driver's repository.
const SIDECAR_MANIFEST: &str = "ruvi-sidecar.toml";
/// Largest `installed.toml` or `ruvi-sidecar.toml` read, in bytes.
const MAX_MANIFEST_LEN: u64 = 64 * 1024;
/// In the text of a driver's fixed file, stands for the driver's executable.
const DRIVER_MARK: &str = "{driver}";
/// What to run to install or fix a driver.
const SYNC_HINT: &str = "run `ruvi --sync`";

/// Why an agent with `tool_paths` doesn't start.
const NO_TOOL_PATHS: &str = "`tool_paths` doesn't work: agents run only the programs in PATH and \
     the ones Ruvi installs; remove it";
/// Why an agent with `egress_hosts` doesn't start.
const NO_EGRESS_HOSTS: &str = "`egress_hosts` is now `sites`: rename it in config.toml";
/// Why an agent with `home_files` doesn't start.
const NO_HOME_FILES: &str =
    "`home_files` doesn't work: the harness sees none of your files outside the project; remove it";

/// One agent the daemon can start, as the user wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    /// Protocol spoken on stdio. `"acp"` is read, but the agent does not start
    /// (harness ADR `0017`).
    pub kind: BackendKind,
    /// Program and arguments of a driver you build yourself. A leading `~/`
    /// means the home directory. Exclusive with `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// Repository of a driver that Ruvi installs from its releases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Release requirement of that driver, like a plugin's `version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Arguments after the installed driver's executable (with `url` only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Sites the agent and its sign-in may reach. Ruvi opens these same ones
    /// to the harness, and nothing else (harness ADR `0087`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<String>,
    /// Refused: the name of `sites` until harness ADR `0087`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_hosts: Option<Value>,
    /// Plain environment variables; replaces the driver's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// Refused: it named programs outside `PATH` (harness ADR `0083`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_paths: Option<Value>,
    /// `false` leaves the provider's program to the user, instead of the one
    /// that Ruvi installs (harness ADR `0059`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<bool>,
    /// Refused: it named your files outside the project (harness ADR `0083`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_files: Option<Value>,
    /// Directories in that home the agent may write; replaces the driver's
    /// default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_writable: Option<Vec<String>>,
    /// Headers the proxy adds for a host (never a driver default).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inject: Vec<InjectHeader>,
    /// Wall-clock limit of one prompt turn, in seconds.
    #[serde(default = "default_turn_timeout_secs")]
    pub turn_timeout_secs: u64,
    /// How long to wait for your answer to a tool ask, in seconds.
    #[serde(default = "default_permission_timeout_secs")]
    pub permission_timeout_secs: u64,
    /// Most tokens each running agent may spend (harness ADR `0008`; never a
    /// driver default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_session_tokens: Option<u64>,
    /// Most each running agent may spend, in USD microdollars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_session_cost_micros: Option<u64>,
}

/// Defaults a driver gives in its `ruvi-sidecar.toml` under `[driver]`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DriverDefaults {
    /// Sites the agent can't work without. They open nothing by themselves:
    /// the user lists them. Older drivers call them `egress_hosts`.
    #[serde(default, alias = "egress_hosts")]
    sites: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    /// Where the provider's own installer puts its program. Out of reach, so
    /// it isn't used: Ruvi installs the program.
    #[serde(default, rename = "tool_paths")]
    _tool_paths: IgnoredAny,
    #[serde(default)]
    home_writable: Vec<String>,
    /// Only the driver sets these: they are what keeps the agent to the
    /// harness's tools (harness ADR `0028`).
    #[serde(default)]
    home_fixed: Vec<FixedFile>,
    /// Only the driver knows how its program signs in (harness ADR `0058`).
    #[serde(default)]
    sign_in: Option<SignInConfig>,
}

/// The part of `ruvi-sidecar.toml` the daemon reads; the rest is Ruvi's.
#[derive(Debug, Deserialize)]
struct SidecarManifest {
    #[serde(default)]
    driver: DriverDefaults,
}

/// The part of Ruvi's `installed.toml` the daemon reads.
#[derive(Debug, Deserialize)]
struct InstalledSidecar {
    url: String,
    executable: String,
}

/// Why an agent table cannot be started.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum AgentConfigError {
    /// Neither or both of `command` and `url`, or a key that needs the other.
    #[error("agent `{id}`: {message}")]
    Shape {
        /// Agent id.
        id: String,
        /// What is wrong.
        message: &'static str,
    },
    /// An ACP agent, which cannot prove that it runs commands only through
    /// the harness (harness ADR `0017`).
    #[error(
        "agent `{0}`: ACP agents can't start, because the harness can't check the commands \
         they run; use one with a driver"
    )]
    AcpRefused(String),
    /// Ruvi has not installed the driver, or installed it from another URL.
    #[error("agent `{id}`: {message}; {SYNC_HINT}")]
    NotInstalled {
        /// Agent id.
        id: String,
        /// What was found.
        message: String,
    },
    /// The installed driver's files cannot be used.
    #[error("agent `{id}`: {path}: {reason}")]
    BadInstall {
        /// Agent id.
        id: String,
        /// Offending file.
        path: String,
        /// Why.
        reason: String,
    },
    /// The resolved settings are unsafe.
    #[error(transparent)]
    Backend(#[from] BackendConfigError),
}

impl AgentConfig {
    /// The launch settings: the program to run plus every setting, with the
    /// driver's defaults where the user wrote none, checked before any
    /// process starts. `sidecars_dir` is Ruvi's [`SIDECARS_DIR`].
    ///
    /// # Errors
    /// An ACP agent, a table that is not one of the two forms, a driver Ruvi has not
    /// installed from this `url`, unreadable install files, or unsafe
    /// settings.
    pub fn resolve(
        &self,
        id: &str,
        sidecars_dir: &Path,
    ) -> Result<BackendConfig, AgentConfigError> {
        if self.kind == BackendKind::Acp {
            return Err(AgentConfigError::AcpRefused(id.to_owned()));
        }
        let shape = |message| AgentConfigError::Shape {
            id: id.to_owned(),
            message,
        };
        if self.tool_paths.is_some() {
            return Err(shape(NO_TOOL_PATHS));
        }
        if self.egress_hosts.is_some() {
            return Err(shape(NO_EGRESS_HOSTS));
        }
        if self.home_files.is_some() {
            return Err(shape(NO_HOME_FILES));
        }
        let (command, defaults) = match (&self.command, &self.url) {
            (Some(_), Some(_)) => return Err(shape("set `command` or `url`, not both")),
            (None, None) => {
                return Err(shape(
                    "set `url` and `version` (a driver Ruvi installs) or `command`",
                ));
            }
            (Some(_), None) if self.version.is_some() || !self.args.is_empty() => {
                return Err(shape("`version` and `args` go with `url`"));
            }
            (None, Some(_)) if self.version.is_none() => {
                return Err(shape("`url` needs `version`, such as \"0.1\""));
            }
            (Some(command), None) => (command.clone(), DriverDefaults::default()),
            (None, Some(url)) => installed_driver(id, url, &self.args, sidecars_dir)?,
        };
        let downloads = self.url.is_some() && self.download != Some(false);
        let program_dir = downloads.then(|| installed_program(id, sidecars_dir));
        let config = BackendConfig {
            program_dir: program_dir.transpose()?.flatten(),
            kind: self.kind,
            command,
            sites: self.sites.clone(),
            needed_sites: defaults.sites,
            env: self.env.clone().unwrap_or(defaults.env),
            home_fixed: defaults.home_fixed,
            sign_in: defaults.sign_in,
            home_writable: self.home_writable.clone().unwrap_or(defaults.home_writable),
            inject: self.inject.clone(),
            turn_timeout_secs: self.turn_timeout_secs,
            permission_timeout_secs: self.permission_timeout_secs,
            max_session_tokens: self.max_session_tokens,
            max_session_cost_micros: self.max_session_cost_micros,
        };
        config.validate(id)?;
        Ok(config)
    }
}

/// The command of the driver Ruvi installed for agent `id`, and its
/// defaults.
fn installed_driver(
    id: &str,
    url: &str,
    args: &[String],
    sidecars_dir: &Path,
) -> Result<(Vec<String>, DriverDefaults), AgentConfigError> {
    if !is_plain_name(id) {
        return Err(AgentConfigError::Shape {
            id: id.to_owned(),
            message: "an agent with `url` needs a name of ASCII letters, digits, `_` or `-`",
        });
    }
    let dir = sidecars_dir.join(HARNESS_PLUGIN_NAME).join(id);
    let installed_path = dir.join(INSTALLED_FILE);
    let Some(text) = read_small(&installed_path, id)? else {
        return Err(AgentConfigError::NotInstalled {
            id: id.to_owned(),
            message: format!("no driver installed at {}", dir.display()),
        });
    };
    let bad = |path: &Path, reason: String| AgentConfigError::BadInstall {
        id: id.to_owned(),
        path: path.display().to_string(),
        reason,
    };
    let installed: InstalledSidecar =
        toml::from_str(&text).map_err(|e| bad(&installed_path, e.to_string()))?;
    if installed.url != url {
        return Err(AgentConfigError::NotInstalled {
            id: id.to_owned(),
            message: format!("the installed driver came from `{}`", installed.url),
        });
    }
    if !is_plain_name(&installed.executable) {
        return Err(bad(
            &installed_path,
            "`executable` is not a file name".into(),
        ));
    }
    let manifest_path = dir.join(SOURCE_DIR).join(SIDECAR_MANIFEST);
    let manifest_text =
        read_small(&manifest_path, id)?.ok_or_else(|| bad(&manifest_path, "missing".into()))?;
    let mut manifest: SidecarManifest =
        toml::from_str(&manifest_text).map_err(|e| bad(&manifest_path, e.to_string()))?;
    let program_path = dir.join(BIN_DIR).join(&installed.executable);
    let program = program_path
        .to_str()
        .ok_or_else(|| bad(&program_path, "the path is not UTF-8".into()))?
        .to_owned();
    for file in &mut manifest.driver.home_fixed {
        if file.text.contains(DRIVER_MARK) {
            if !is_plain_text(&program) {
                let reason = "a quote, `\\` or control character in the path".into();
                return Err(bad(&program_path, reason));
            }
            file.text = file.text.replace(DRIVER_MARK, &program);
        }
    }
    let mut command = vec![program];
    command.extend(args.iter().cloned());
    Ok((command, manifest.driver))
}

/// Reads a small text file; `None` when it does not exist.
pub(crate) fn read_small(path: &Path, id: &str) -> Result<Option<String>, AgentConfigError> {
    let bad = |reason: String| AgentConfigError::BadInstall {
        id: id.to_owned(),
        path: path.display().to_string(),
        reason,
    };
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(bad(e.to_string())),
    };
    let mut text = String::new();
    file.take(MAX_MANIFEST_LEN + 1)
        .read_to_string(&mut text)
        .map_err(|e| bad(e.to_string()))?;
    if text.len() as u64 > MAX_MANIFEST_LEN {
        return Err(bad(format!("larger than {MAX_MANIFEST_LEN} bytes")));
    }
    Ok(Some(text))
}

/// Whether `text` stays one quoted word in JSON, TOML and a shell.
fn is_plain_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() || matches!(c, '\'' | '"' | '\\'))
}

/// ASCII letters, digits, `_` and `-`, as Ruvi names sidecars; never a path.
pub(crate) fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        && matches!(
            Path::new(name).components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(_)]
        )
}

/// Ruvi's sidecar directory: `$XDG_DATA_HOME/ruvi/plugin-sidecars` or
/// `$HOME/.local/share/ruvi/plugin-sidecars`.
#[must_use]
pub fn default_sidecars_dir() -> PathBuf {
    crate::trusted_config::default_ruvi_data_dir().join(SIDECARS_DIR)
}

#[cfg(test)]
#[path = "config_agents_tests.rs"]
mod tests;
