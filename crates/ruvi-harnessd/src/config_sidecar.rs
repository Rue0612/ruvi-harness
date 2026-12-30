//! What Ruvi installed for the harness beside it (Ruvi decision 0025): the
//! drivers of agents and the tools for them.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::trusted_config::HARNESS_PLUGIN_NAME;

/// Directory under Ruvi's data home holding every plugin's sidecars.
pub const SIDECARS_DIR: &str = "plugin-sidecars";
/// What to run to install or fix one.
pub const SYNC_HINT: &str = "run `ruvi --sync`";
/// File Ruvi writes in an installed sidecar, naming its URL and executable.
pub(crate) const INSTALLED_FILE: &str = "installed.toml";
/// Directory of an installed sidecar holding its executable.
pub(crate) const BIN_DIR: &str = "bin";
/// Directory of an installed sidecar holding its source at the release.
const SOURCE_DIR: &str = "source";
/// Manifest at the root of a sidecar's repository.
const SIDECAR_MANIFEST: &str = "ruvi-sidecar.toml";
/// Largest `installed.toml` or `ruvi-sidecar.toml` read, in bytes.
const MAX_MANIFEST_LEN: u64 = 64 * 1024;

/// What is wrong with what Ruvi installed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InstallProblem {
    /// Nothing is installed, or it came from another URL.
    NotInstalled(String),
    /// A file of it can't be used.
    Bad {
        /// Offending file.
        path: String,
        /// Why.
        reason: String,
    },
}

impl InstallProblem {
    /// `path` can't be used because of `reason`.
    pub(crate) fn bad(path: &Path, reason: impl Into<String>) -> Self {
        Self::Bad {
            path: path.display().to_string(),
            reason: reason.into(),
        }
    }
}

/// The part of Ruvi's `installed.toml` the daemon reads.
#[derive(Debug, Deserialize)]
struct InstalledFile {
    url: String,
    executable: String,
}

/// A sidecar that Ruvi installed.
#[derive(Debug)]
pub(crate) struct InstalledSidecar {
    /// Its program.
    pub(crate) program: PathBuf,
    manifest: PathBuf,
}

impl InstalledSidecar {
    /// Its `ruvi-sidecar.toml` of the installed release.
    pub(crate) fn manifest<T: DeserializeOwned>(&self) -> Result<T, InstallProblem> {
        let bad = |reason| InstallProblem::bad(&self.manifest, reason);
        let text = read_small(&self.manifest)?.ok_or_else(|| bad("missing".to_owned()))?;
        toml::from_str(&text).map_err(|err| bad(err.to_string()))
    }
}

/// The `kind` of sidecar that Ruvi installed as `id` from `url`. `id` must be
/// a plain name.
pub(crate) fn installed_sidecar(
    kind: &str,
    id: &str,
    url: &str,
    sidecars_dir: &Path,
) -> Result<InstalledSidecar, InstallProblem> {
    let dir = sidecars_dir.join(HARNESS_PLUGIN_NAME).join(id);
    let path = dir.join(INSTALLED_FILE);
    let Some(text) = read_small(&path)? else {
        let message = format!("no {kind} installed at {}", dir.display());
        return Err(InstallProblem::NotInstalled(message));
    };
    let installed: InstalledFile =
        toml::from_str(&text).map_err(|err| InstallProblem::bad(&path, err.to_string()))?;
    if installed.url != url {
        let message = format!("the installed {kind} came from `{}`", installed.url);
        return Err(InstallProblem::NotInstalled(message));
    }
    if !is_plain_name(&installed.executable) {
        let reason = "`executable` is not a file name";
        return Err(InstallProblem::bad(&path, reason));
    }
    Ok(InstalledSidecar {
        program: dir.join(BIN_DIR).join(&installed.executable),
        manifest: dir.join(SOURCE_DIR).join(SIDECAR_MANIFEST),
    })
}

/// Reads a small text file; `None` when it does not exist.
pub(crate) fn read_small(path: &Path) -> Result<Option<String>, InstallProblem> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(InstallProblem::bad(path, err.to_string())),
    };
    let mut text = String::new();
    file.take(MAX_MANIFEST_LEN + 1)
        .read_to_string(&mut text)
        .map_err(|err| InstallProblem::bad(path, err.to_string()))?;
    if text.len() as u64 > MAX_MANIFEST_LEN {
        let reason = format!("larger than {MAX_MANIFEST_LEN} bytes");
        return Err(InstallProblem::bad(path, reason));
    }
    Ok(Some(text))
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
