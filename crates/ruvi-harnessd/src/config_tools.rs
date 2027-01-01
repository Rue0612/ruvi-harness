//! Tools in trusted config: `[plugin.ruvi-harness.config.tools.<id>]` tables
//! (harness decision `0114`).
//!
//! A tool is a program that Ruvi installs from its releases, as it does a
//! driver. What agents are told of it comes from its `ruvi-sidecar.toml` at
//! the installed version, never from the running program. The user writes what
//! it may have, and a version that needs more doesn't start.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use collective::mcp::{TOOL_LIST_CAPSULES, TOOL_READ_CAPSULE};
use collective::team::TOOL_TEAM_FORM;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::agent_mcp_service::AGENT_TOOLS;
use crate::config_sidecar::{InstallProblem, SYNC_HINT, installed_sidecar, is_plain_name};
use crate::hidden_chars::is_hidden;

/// How long a tool stays open without use, unless the table says otherwise.
const DEFAULT_IDLE_SECS: u64 = 300;
/// Longest name of a tool: what providers take, less the harness's prefix.
const MAX_NAME_LEN: usize = 32;
/// Most bytes of what agents are told of one tool. They pay for it in every
/// conversation.
const MAX_DEFINITION_LEN: usize = 8 * 1024;
/// Names of the harness's tools that are not in [`AGENT_TOOLS`].
const OTHER_TOOLS: &[&str] = &[TOOL_TEAM_FORM, TOOL_LIST_CAPSULES, TOOL_READ_CAPSULE];

/// What a tool may have besides reading and changing the agent's copy of the
/// project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolRight {
    /// Open terminals of its own, inside its sandbox.
    Terminal,
    /// Run what the agent built, with the rights of `cargo test`.
    RunProject,
    /// Draw pictures with the look of the user's terminal, in a sandbox
    /// without the project (decision `0120`).
    Picture,
}

impl ToolRight {
    /// Its name in the config.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::RunProject => "run-project",
            Self::Picture => "picture",
        }
    }
}

/// One tool, as the user wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolConfig {
    /// Repository of the tool, which Ruvi installs from its releases.
    pub url: String,
    /// Release requirement, like a plugin's `version`.
    pub version: String,
    /// What it may have. Nothing is given that isn't here.
    #[serde(default)]
    pub allow: Vec<ToolRight>,
    /// Seconds without use after which it is closed.
    #[serde(default = "default_idle_secs")]
    pub idle_secs: u64,
}

const fn default_idle_secs() -> u64 {
    DEFAULT_IDLE_SECS
}

/// The part of a tool's `ruvi-sidecar.toml` the daemon reads; the rest is
/// Ruvi's.
#[derive(Debug, Deserialize)]
struct ToolManifest {
    tool: ToolTable,
}

/// What a tool says of itself under `[tool]`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolTable {
    name: String,
    description: String,
    #[serde(default)]
    needs: Vec<ToolRight>,
    input_schema: Map<String, Value>,
}

/// A tool that agents can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledTool {
    /// The name agents call it by.
    pub name: String,
    /// Its `tools/list` entry.
    pub definition: Value,
    /// Its program.
    pub program: PathBuf,
    /// What it gets: what it needs, all of it allowed by the user.
    pub rights: Vec<ToolRight>,
    /// How long it stays open without use.
    pub idle: Duration,
}

impl InstalledTool {
    /// Whether it gets `right`.
    #[must_use]
    pub fn has(&self, right: ToolRight) -> bool {
        self.rights.contains(&right)
    }
}

/// Why a tool can't be used.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("tool `{id}`: {message}")]
pub struct ToolConfigError {
    id: String,
    message: String,
}

impl ToolConfig {
    /// The tool that Ruvi installed for this table. `sidecars_dir` is where
    /// Ruvi installs them.
    ///
    /// # Errors
    /// Ruvi has not installed it from this `url`, its files can't be used, or
    /// it needs what the user didn't allow.
    pub fn resolve(&self, id: &str, sidecars_dir: &Path) -> Result<InstalledTool, ToolConfigError> {
        let error = |message: String| ToolConfigError {
            id: id.to_owned(),
            message,
        };
        if !is_plain_name(id) {
            let rule = "its id can only have ASCII letters, digits, `_` or `-`";
            return Err(error(rule.to_owned()));
        }
        let problem = |problem| {
            error(match problem {
                InstallProblem::NotInstalled(message) => format!("{message}; {SYNC_HINT}"),
                InstallProblem::Bad { path, reason } => format!("{path}: {reason}"),
            })
        };
        let installed = installed_sidecar("tool", id, &self.url, sidecars_dir).map_err(problem)?;
        let ToolManifest { tool } = installed.manifest().map_err(problem)?;
        let missing = tool.needs.iter().find(|need| !self.allow.contains(need));
        if let Some(missing) = missing {
            return Err(error(format!(
                "this version needs `{0}`: add \"{0}\" to its `allow`, or go back to a version \
                 that doesn't",
                missing.name()
            )));
        }
        tool.check().map_err(error)?;
        Ok(InstalledTool {
            definition: tool.definition(),
            name: tool.name,
            program: installed.program,
            rights: tool.needs,
            idle: Duration::from_secs(self.idle_secs),
        })
    }
}

/// Every tool of `tools`, in the order of their ids: always the same, since
/// agents pay for a list that changes.
///
/// # Errors
/// One of them can't be used, or two have the same name.
pub fn resolve_all(
    tools: &BTreeMap<String, ToolConfig>,
    sidecars_dir: &Path,
) -> Result<Vec<InstalledTool>, ToolConfigError> {
    let mut installed: Vec<InstalledTool> = Vec::new();
    for (id, config) in tools {
        let tool = config.resolve(id, sidecars_dir)?;
        if installed.iter().any(|other| other.name == tool.name) {
            return Err(ToolConfigError {
                id: id.clone(),
                message: format!("another tool is named `{}` too", tool.name),
            });
        }
        installed.push(tool);
    }
    Ok(installed)
}

impl ToolTable {
    /// Refuses a name or a text that could pass for something else.
    fn check(&self) -> Result<(), String> {
        let name = &self.name;
        let is_word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
        // Drivers split a tool's name from its server's at `__`.
        if name.is_empty()
            || name.len() > MAX_NAME_LEN
            || name.contains("__")
            || !name.bytes().all(is_word)
        {
            return Err(format!(
                "its name must have up to {MAX_NAME_LEN} lowercase letters, digits or single `_`"
            ));
        }
        if AGENT_TOOLS
            .iter()
            .chain(OTHER_TOOLS)
            .any(|taken| taken == name)
        {
            return Err(format!("the harness has its own tool `{name}`"));
        }
        if self.input_schema.get("type").and_then(Value::as_str) != Some("object") {
            return Err("its `input_schema` must be of type \"object\"".to_owned());
        }
        let text = self.definition().to_string();
        if text.len() > MAX_DEFINITION_LEN {
            return Err(format!(
                "its description and schema have more than {MAX_DEFINITION_LEN} bytes"
            ));
        }
        if has_hidden(&self.definition()) {
            return Err("its description or schema has hidden characters".to_owned());
        }
        Ok(())
    }

    fn definition(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
        })
    }
}

/// Whether a text in `value` has a character that shows nothing. A line may
/// break.
fn has_hidden(value: &Value) -> bool {
    let hides = |text: &str| text.chars().any(|c| c != '\n' && is_hidden(c));
    match value {
        Value::String(text) => hides(text),
        Value::Array(items) => items.iter().any(has_hidden),
        Value::Object(fields) => fields.iter().any(|(k, v)| hides(k) || has_hidden(v)),
        _ => false,
    }
}

#[cfg(test)]
#[path = "config_tools_tests.rs"]
mod tests;
