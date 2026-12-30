//! The provider's program that Ruvi installed for a driver (harness ADR
//! `0059`), such as Claude Code: where it is, and how the driver finds it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::agents_launch::PATH_ENV;
use crate::config_agents::AgentConfigError;
use crate::config_backends::BackendConfig;
use crate::config_sidecar::{BIN_DIR, INSTALLED_FILE, InstallProblem, is_plain_name, read_small};
use crate::trusted_config::HARNESS_PLUGIN_NAME;

/// Ruvi's directory of the programs that drivers run, next to the drivers'.
const PROGRAMS_DIR: &str = "plugin-programs";

/// The part of the program's `installed.toml` the daemon reads.
#[derive(Deserialize)]
struct InstalledProgram {
    executable: String,
}

/// The directory of the program Ruvi installed for the driver of agent `id`,
/// if there is one. `sidecars_dir` is where the drivers are.
pub(crate) fn installed_program(
    id: &str,
    sidecars_dir: &Path,
) -> Result<Option<PathBuf>, AgentConfigError> {
    let dir = sidecars_dir
        .with_file_name(PROGRAMS_DIR)
        .join(HARNESS_PLUGIN_NAME)
        .join(id);
    let path = dir.join(INSTALLED_FILE);
    let problem = |problem| AgentConfigError::of(id, problem);
    let Some(text) = read_small(&path).map_err(problem)? else {
        return Ok(None);
    };
    let installed: InstalledProgram = toml::from_str(&text)
        .map_err(|err| problem(InstallProblem::bad(&path, err.to_string())))?;
    if !is_plain_name(&installed.executable) {
        let reason = "`executable` is not a file name";
        return Err(problem(InstallProblem::bad(&path, reason)));
    }
    Ok(Some(dir.join(BIN_DIR)))
}

impl BackendConfig {
    /// The daemon's `$PATH`, with the program Ruvi installed first, so the
    /// driver doesn't find another copy.
    pub(crate) fn search_path(&self) -> Option<OsString> {
        let path = std::env::var_os(PATH_ENV);
        let Some(dir) = &self.program_dir else {
            return path;
        };
        let rest = path.iter().flat_map(std::env::split_paths);
        // A `:` in the directory can't be written in a `$PATH`.
        std::env::join_paths(std::iter::once(dir.clone()).chain(rest))
            .ok()
            .or(path.clone())
    }
}

#[cfg(test)]
#[path = "config_program_tests.rs"]
mod tests;
