//! Where agents have a memory (`[plugin.ruvi-harness.config.memory]`, harness
//! decision `0103`).

use std::fs;
use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize, de::Error};

use crate::config_backends::{HOME_PREFIX, expand_home};

/// The memory's switch, for all projects and for each one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryConfig {
    /// `false` turns it off in every project.
    pub on: bool,
    /// Projects without it. A folder counts for every project inside it, and
    /// a leading `~/` means the home directory.
    #[serde(deserialize_with = "folders")]
    pub off_in: Vec<String>,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            on: true,
            off_in: Vec::new(),
        }
    }
}

impl MemoryConfig {
    /// Whether agents of the project at `repo_root` have a memory.
    #[must_use]
    pub fn is_on_in(&self, repo_root: &Path) -> bool {
        let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let root = real(repo_root);
        self.on
            && !self
                .off_in
                .iter()
                .any(|off| root.starts_with(real(&expand_home(off))))
    }
}

/// Refuses a folder that could never match, which would leave the memory on
/// where the user turned it off.
fn folders<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let folders = Vec::<String>::deserialize(deserializer)?;
    let vague = |folder: &&String| {
        !folder.starts_with(HOME_PREFIX) && !Path::new(folder.as_str()).is_absolute()
    };
    if let Some(folder) = folders.iter().find(vague) {
        return Err(D::Error::custom(format!(
            "`off_in` needs whole paths, or paths from `~/`, and `{folder}` is neither"
        )));
    }
    Ok(folders)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(value: serde_json::Value) -> Result<MemoryConfig, String> {
        serde_json::from_value(value).map_err(|err| err.to_string())
    }

    #[test]
    fn it_is_on_unless_the_user_says_otherwise() {
        let root = Path::new("/p/ruvi");
        assert!(read(json!({})).unwrap().is_on_in(root));
        assert!(!read(json!({ "on": false })).unwrap().is_on_in(root));
    }

    #[test]
    fn a_folder_turns_it_off_for_itself_and_what_is_inside() {
        let config = read(json!({ "off_in": ["/p/work", "/p/secret"] })).unwrap();
        for off in ["/p/work", "/p/work/site", "/p/secret"] {
            assert!(!config.is_on_in(Path::new(off)), "{off}");
        }
        for on in ["/p", "/p/workshop", "/q/p/work"] {
            assert!(config.is_on_in(Path::new(on)), "{on}");
        }
    }

    #[test]
    fn a_link_to_the_project_counts_as_the_project() {
        let tmp = tempfile::tempdir().unwrap();
        let (real, link) = (tmp.path().join("real"), tmp.path().join("link"));
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let config = read(json!({ "off_in": [link] })).unwrap();
        assert!(!config.is_on_in(&real));
    }

    #[test]
    fn a_folder_that_could_never_match_is_refused() {
        for bad in ["ruvi", "", "./ruvi", "~"] {
            let why = read(json!({ "off_in": [bad] })).unwrap_err();
            assert!(why.contains("off_in"), "{why}");
        }
        assert!(read(json!({ "off_in": ["~/ruvi"] })).is_ok());
        assert!(read(json!({ "of_in": [] })).is_err());
    }
}
