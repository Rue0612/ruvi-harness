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

/// Name of the harness plugin inside Ruvi's `config.toml`: the
/// `[plugin.ruvi-harness]` table (Ruvi ADR 0023).
pub const HARNESS_PLUGIN_NAME: &str = "ruvi-harness";
/// Key holding a plugin's options inside its `[plugin.<name>]` table
/// (`[plugin.<name>.config]`).
pub const PLUGIN_CONFIG_KEY: &str = "config";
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
    /// Invalid TOML syntax or invalid `ruvi-harness` config key.
    #[error("invalid trusted config: {0}")]
    Parse(#[from] toml::de::Error),
    /// The harness section exists but has the wrong shape (for example
    /// `[plugin.ruvi-harness]` is not a table). Never ignored, so a typo cannot
    /// silently turn into default policy.
    #[error("invalid trusted config: `{section}` must be a table")]
    NotATable {
        /// Dotted name of the offending section.
        section: String,
    },
    /// The harness is configured in a form Ruvi no longer reads (`[[plugin]]`
    /// or `[plugins.ruvi-harness]`, before Ruvi ADR 0023). Refused rather than
    /// ignored, so the policy written there never silently becomes defaults.
    #[error(
        "invalid trusted config: {form} is no longer read; rename it to [plugin.{HARNESS_PLUGIN_NAME}]"
    )]
    RemovedForm {
        /// The header as the user wrote it.
        form: String,
    },
    /// A key of `[plugin.ruvi-harness.config]` that was renamed (harness ADRs
    /// `0006` and `0007`). Refused rather than ignored, so what is written
    /// there is never silently dropped.
    #[error("invalid trusted config: {from} is now {to}")]
    RenamedKey {
        /// The header or key as it was.
        from: String,
        /// The header or key to write instead.
        to: String,
    },
}

#[derive(Debug, Default, Deserialize)]
struct RuviConfigRoot {
    /// `[plugin.<name>]` tables (Ruvi ADR 0023); a `[[plugin]]` array is the
    /// removed form. Kept as a raw value so either shape can be reported.
    #[serde(default)]
    plugin: Option<toml::Value>,
    /// `[plugins.<name>]` tables, the form Ruvi ADR 0023 replaced. Only the
    /// harness's own key is looked at, to report it.
    #[serde(default)]
    plugins: toml::Table,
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

/// Ruvi's data home: `$XDG_DATA_HOME/ruvi` or `$HOME/.local/share/ruvi`.
#[must_use]
pub fn default_ruvi_data_dir() -> PathBuf {
    if let Some(xdg) = non_empty_env(XDG_DATA_HOME_ENV) {
        return PathBuf::from(xdg).join(RUVI_DIR_NAME);
    }
    if let Some(home) = non_empty_env(HOME_ENV) {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join(RUVI_DIR_NAME);
    }
    PathBuf::from(RUVI_DIR_NAME)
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

/// Parses Ruvi's `config.toml` text and extracts the options of the
/// `ruvi-harness` plugin (`[plugin.ruvi-harness.config]`), ignoring unrelated
/// editor/plugin tables.
///
/// An absent section yields defaults; a present but malformed one, or one in a
/// form Ruvi no longer reads, is an error.
pub fn parse_trusted_config(toml_text: &str) -> Result<HarnessConfig, TrustedConfigError> {
    let root: RuviConfigRoot = toml::from_str(toml_text)?;
    if root.plugins.contains_key(HARNESS_PLUGIN_NAME) {
        return Err(TrustedConfigError::RemovedForm {
            form: format!("[plugins.{HARNESS_PLUGIN_NAME}]"),
        });
    }
    let plugins = match root.plugin {
        None => return Ok(HarnessConfig::default()),
        Some(toml::Value::Table(plugins)) => plugins,
        Some(toml::Value::Array(_)) => {
            return Err(TrustedConfigError::RemovedForm {
                form: REMOVED_ARRAY_FORM.to_owned(),
            });
        }
        Some(_) => {
            return Err(TrustedConfigError::NotATable {
                section: PLUGIN_KEY.to_owned(),
            });
        }
    };
    let Some(section) = plugins.get(HARNESS_PLUGIN_NAME) else {
        return Ok(HarnessConfig::default());
    };
    let toml::Value::Table(entry) = section else {
        return Err(TrustedConfigError::NotATable {
            section: format!("{PLUGIN_KEY}.{HARNESS_PLUGIN_NAME}"),
        });
    };
    config_from(entry.get(PLUGIN_CONFIG_KEY).cloned(), || {
        format!("{PLUGIN_KEY}.{HARNESS_PLUGIN_NAME}.{PLUGIN_CONFIG_KEY}")
    })
}

/// Top-level key of Ruvi's `[plugin.<name>]` tables.
const PLUGIN_KEY: &str = "plugin";
/// Key of the agent tables in the harness config (harness ADR `0006`).
const AGENTS_KEY: &str = "agents";
/// What [`AGENTS_KEY`] was called before harness ADR `0006`.
const RENAMED_AGENTS_KEY: &str = "backends";
/// Key of the ordered fallback agent ids (harness ADR `0007`).
const FALLBACK_KEY: &str = "fallback_agents";
/// What [`FALLBACK_KEY`] was called before harness ADR `0007`.
const RENAMED_FALLBACK_KEY: &str = "fallback_backends";
/// The array-of-tables header Ruvi no longer reads.
const REMOVED_ARRAY_FORM: &str = "[[plugin]]";

/// Deserializes an optional `config` value, rejecting a non-table.
fn config_from(
    value: Option<toml::Value>,
    section: impl FnOnce() -> String,
) -> Result<HarnessConfig, TrustedConfigError> {
    match value {
        None => Ok(HarnessConfig::default()),
        Some(toml::Value::Table(table)) if table.contains_key(RENAMED_AGENTS_KEY) => {
            let base = section();
            Err(TrustedConfigError::RenamedKey {
                from: format!("[{base}.{RENAMED_AGENTS_KEY}.<id>]"),
                to: format!("[{base}.{AGENTS_KEY}.<id>]"),
            })
        }
        Some(toml::Value::Table(table)) if table.contains_key(RENAMED_FALLBACK_KEY) => {
            Err(TrustedConfigError::RenamedKey {
                from: format!("[{}] {RENAMED_FALLBACK_KEY}", section()),
                to: FALLBACK_KEY.to_owned(),
            })
        }
        Some(value @ toml::Value::Table(_)) => Ok(value.try_into()?),
        Some(_) => Err(TrustedConfigError::NotATable { section: section() }),
    }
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
