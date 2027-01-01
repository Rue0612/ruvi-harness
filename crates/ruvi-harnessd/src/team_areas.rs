//! The areas of every project, in memory and on disk (decision `0034`).
//!
//! `<data dir>/areas/<project key>.json` holds those of one project. Only
//! the user sets them, and nothing is read from the repository. They stay
//! until the user changes them: they are settings, not a record of work.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use collective::team::areas::Areas;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::hidden_chars::show_hidden;
use crate::private_store::write_whole;
use crate::worktrees::project_key;

/// Directory under the data directory that holds the areas.
const AREAS_DIR: &str = "areas";
/// How the file of a project ends.
const FILE_SUFFIX: &str = ".json";

/// The file of one project.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    repo_root: PathBuf,
    areas: Areas,
}

/// The areas of every project.
#[derive(Debug)]
pub struct ProjectAreas {
    dir: PathBuf,
    projects: BTreeMap<PathBuf, Areas>,
}

impl ProjectAreas {
    /// Those under `data_dir`, once they are [loaded](Self::load).
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join(AREAS_DIR),
            projects: BTreeMap::new(),
        }
    }

    /// Reads every project's file. One that is damaged only stays out.
    ///
    /// # Errors
    ///
    /// When the directory can't be read.
    pub fn load(&mut self) -> io::Result<()> {
        let entries = match fs::read_dir(&self.dir) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_none_or(|end| end != "json") {
                continue;
            }
            let read = || -> io::Result<Saved> { Ok(serde_json::from_slice(&fs::read(&path)?)?) };
            match read() {
                Ok(saved) => {
                    self.projects.insert(saved.repo_root, saved.areas);
                }
                Err(err) => {
                    let path = path.display();
                    eprintln!("ruvi-harnessd: the teams in `{path}` are not read: {err}");
                }
            }
        }
        Ok(())
    }

    /// The areas of the project at `root`.
    #[must_use]
    pub fn of(&self, root: &Path) -> Areas {
        self.projects.get(root).cloned().unwrap_or_default()
    }

    /// Keeps `areas` as those of the project at `root`.
    ///
    /// # Errors
    ///
    /// When they can't be written. The old ones stay then.
    pub fn set(&mut self, root: &Path, areas: Areas) -> io::Result<()> {
        let saved = Saved {
            repo_root: root.to_path_buf(),
            areas,
        };
        let name = format!("{}{FILE_SUFFIX}", project_key(root));
        write_whole(&self.dir, &name, &serde_json::to_vec(&saved)?)?;
        self.projects.insert(saved.repo_root, saved.areas);
        Ok(())
    }

    /// Every area of every project, for `agent/list`.
    #[must_use]
    pub fn list(&self) -> Vec<Value> {
        let projects = self.projects.iter();
        projects
            .flat_map(|(root, areas)| areas_json(root, areas))
            .collect()
    }
}

/// The areas of the project at `root`, as clients get them.
#[must_use]
pub fn areas_json(root: &Path, areas: &Areas) -> Vec<Value> {
    let list = areas.list().iter().map(|area| {
        json!({
            "repoRoot": root,
            "id": area.id,
            "name": show_hidden(&area.name),
            "paths": area.paths,
            "place": area.place,
            "chosen": area.chosen,
            "with": area.with,
        })
    });
    list.collect()
}

#[cfg(test)]
#[path = "team_areas_tests.rs"]
mod tests;
