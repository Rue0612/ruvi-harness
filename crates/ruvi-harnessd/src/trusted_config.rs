//! Direct TCB loader for Ruvi's user configuration (`~/.config/ruvi/config.toml`)
//! and default plugin data path alignment (`~/.local/share/ruvi/plugin-data/ruvi-harness`)
//! per Ruvi ADR 0013 & ADR 0015.
//!
//! `ruvi-harnessd` reads `~/.config/ruvi/config.toml` directly so neither an
//! untrusted repository nor a client connecting over `daemon.sock` can escalate
//! quotas, permissions, or `write_policy`.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::HarnessConfig;

/// Name of the `[[plugin]]` entry inside Ruvi's `config.toml`.
pub const HARNESS_PLUGIN_NAME: &str = "ruvi-harness";
/// Filename of Ruvi's user configuration.
pub const RUVI_CONFIG_FILE: &str = "config.toml";
/// Subdirectory under XDG config/data homes owned by Ruvi.
pub const RUVI_DIR_NAME: &str = "ruvi";
/// Subdirectory under Ruvi's data home holding per-plugin state (`daemon.sock`,
/// worktrees, capsules).
pub const PLUGIN_DATA_DIR: &str = "plugin-data";
/// Environment override for the daemon's data/socket directory.
pub const DATA_DIR_ENV: &str = "RUVI_HARNESS_DATA_DIR";
/// XDG config home environment variable.
pub const XDG_CONFIG_HOME_ENV: &str = "XDG_CONFIG_HOME";
/// XDG data home environment variable.
pub const XDG_DATA_HOME_ENV: &str = "XDG_DATA_HOME";
/// Home directory environment variable.
pub const HOME_ENV: &str = "HOME";

/// Failure reading or validating the trusted user configuration file.
#[derive(Debug, thiserror::Error)]
pub enum TrustedConfigError {
    /// Reading the config file failed (other than `NotFound`).
    #[error("cannot read `{path}`: {source}")]
    Io {
        /// Config path that failed to read.
        path: PathBuf,
        /// Underlying filesystem error.
        source: io::Error,
    },
    /// Invalid TOML syntax or invalid `ruvi-harness` `[plugin.config]` key.
    #[error("invalid trusted config: {0}")]
    Parse(#[from] toml::de::Error),
}

#[derive(Debug, Default, Deserialize)]
struct RuviConfigRoot {
    #[serde(default)]
    plugin: Vec<PluginEntry>,
}

#[derive(Debug, Deserialize)]
struct PluginEntry {
    name: String,
    #[serde(default)]
    config: Option<toml::Value>,
}

/// Resolves the default trusted Ruvi configuration file path:
/// `$XDG_CONFIG_HOME/ruvi/config.toml` or `$HOME/.config/ruvi/config.toml`.
#[must_use]
pub fn default_ruvi_config_path() -> PathBuf {
    if let Some(xdg) = non_empty_env(XDG_CONFIG_HOME_ENV) {
        return PathBuf::from(xdg)
            .join(RUVI_DIR_NAME)
            .join(RUVI_CONFIG_FILE);
    }
    if let Some(home) = non_empty_env(HOME_ENV) {
        return PathBuf::from(home)
            .join(".config")
            .join(RUVI_DIR_NAME)
            .join(RUVI_CONFIG_FILE);
    }
    PathBuf::from(RUVI_CONFIG_FILE)
}

/// Resolves the default `ruvi-harnessd` data directory, aligned with Ruvi's
/// `plugin_data_dir("ruvi-harness")` so the sandboxed plugin reaches
/// `daemon.sock` without loosening Ruvi's plugin sandbox:
/// `$RUVI_HARNESS_DATA_DIR`, `$XDG_DATA_HOME/ruvi/plugin-data/ruvi-harness`, or
/// `$HOME/.local/share/ruvi/plugin-data/ruvi-harness`.
#[must_use]
pub fn default_harness_data_dir() -> PathBuf {
    if let Some(override_dir) = non_empty_env(DATA_DIR_ENV) {
        return PathBuf::from(override_dir);
    }
    if let Some(xdg) = non_empty_env(XDG_DATA_HOME_ENV) {
        return PathBuf::from(xdg)
            .join(RUVI_DIR_NAME)
            .join(PLUGIN_DATA_DIR)
            .join(HARNESS_PLUGIN_NAME);
    }
    if let Some(home) = non_empty_env(HOME_ENV) {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join(RUVI_DIR_NAME)
            .join(PLUGIN_DATA_DIR)
            .join(HARNESS_PLUGIN_NAME);
    }
    PathBuf::from(HARNESS_PLUGIN_NAME)
}

fn non_empty_env(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|v| OsStr::new(v) != OsStr::new(""))
}

/// Parses Ruvi's `config.toml` text and extracts `[plugin.config]` for the
/// `ruvi-harness` entry (ignoring unrelated editor/plugin tables).
pub fn parse_trusted_config(toml_text: &str) -> Result<HarnessConfig, TrustedConfigError> {
    let root: RuviConfigRoot = toml::from_str(toml_text)?;
    let Some(entry) = root
        .plugin
        .into_iter()
        .find(|p| p.name == HARNESS_PLUGIN_NAME)
    else {
        return Ok(HarnessConfig::default());
    };
    let Some(table) = entry.config else {
        return Ok(HarnessConfig::default());
    };
    Ok(table.try_into()?)
}

/// Loads `~/.config/ruvi/config.toml` (or an explicit override path). A missing
/// file yields [`HarnessConfig::default`].
pub fn load_trusted_config(path: &Path) -> Result<HarnessConfig, TrustedConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_trusted_config(&text),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(HarnessConfig::default()),
        Err(source) => Err(TrustedConfigError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg(test)]
#[path = "trusted_config_tests.rs"]
mod tests;
