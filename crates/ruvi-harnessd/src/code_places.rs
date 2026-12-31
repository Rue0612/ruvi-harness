//! The folders and places of the parts on the code map, kept from one look
//! to the next (harness decision `0115`): a small change to the code would
//! move most of them if they were found anew.
//!
//! `<data dir>/code-map/<project key>.places.json` holds the names of the
//! parts of each program with a column, a row and a folder. It says nothing
//! about when the user looked, and it is written only when one changes.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use collective::cartography::parts::Parts;
use collective::cartography::places::{Places, arrange};
use collective::team::suggest::folders::{Folders, follow_code};
use serde::{Deserialize, Serialize};

use crate::shared::{Changing, SharedDir};

/// How the file of a project ends.
const SUFFIX: &str = ".places.json";

/// Whether the file `name` has the places of a project.
pub(crate) fn is_places(name: &str) -> bool {
    name.ends_with(SUFFIX)
}

/// Where the parts of one program are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub(crate) places: Places,
    pub(crate) folders: Folders,
}

/// What is kept of each program, by its directory.
pub(crate) type ProgramPlaces = BTreeMap<String, Kept>;

/// The file of one project.
pub(crate) struct SavedPlaces {
    dir: SharedDir,
    name: String,
}

impl SavedPlaces {
    pub(crate) fn new(dir: SharedDir, project_key: &str) -> Self {
        Self {
            dir,
            name: format!("{project_key}{SUFFIX}"),
        }
    }

    /// A damaged file counts as none, and the next look replaces it.
    fn load(&self) -> ProgramPlaces {
        let read = self.dir.read(&self.name).ok().flatten();
        let read = read.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        read.unwrap_or_default()
    }

    fn save(&self, changing: &Changing, places: &ProgramPlaces) -> io::Result<()> {
        let bytes = serde_json::to_vec(places)?;
        self.dir.write(changing, &self.name, &bytes)
    }

    /// Saves `now`, found from `before`, unless the file changed meanwhile:
    /// the folders that the user kept then must stay.
    fn save_after(&self, before: &ProgramPlaces, now: &ProgramPlaces) -> io::Result<()> {
        let changing = self.dir.change()?;
        if self.load() == *before {
            self.save(&changing, now)?;
        }
        Ok(())
    }

    /// Where the parts of `programs` are. One that was not here before gets
    /// its folders from `suggest`; one that is gone keeps nothing.
    ///
    /// What cannot be saved is found again next time.
    pub(crate) fn of(
        &self,
        programs: &BTreeMap<String, Parts>,
        mut suggest: impl FnMut(&Parts) -> Folders,
    ) -> ProgramPlaces {
        let before = self.load();
        let now: ProgramPlaces = programs
            .iter()
            .map(|(dir, parts)| {
                let kept = match before.get(dir) {
                    Some(kept) => {
                        let known: BTreeSet<String> = kept.places.keys().cloned().collect();
                        Kept {
                            places: places(parts, &kept.places),
                            folders: follow_code(&kept.folders, parts, &known),
                        }
                    }
                    None => Kept {
                        places: places(parts, &Places::new()),
                        folders: suggest(parts),
                    },
                };
                (dir.clone(), kept)
            })
            .collect();
        if now != before {
            let _ = self.save_after(&before, &now);
        }
        now
    }

    /// The folders of the program in `dir`, as they were last.
    pub(crate) fn folders_of(&self, dir: &str) -> Folders {
        let kept = self.load().remove(dir);
        kept.map(|kept| kept.folders).unwrap_or_default()
    }

    /// Keeps `folders` for the program in `dir`, whose places are there
    /// since its map was shown. Answers whether they are.
    pub(crate) fn keep_folders(&self, dir: &str, folders: Folders) -> io::Result<bool> {
        let changing = self.dir.change()?;
        let mut programs = self.load();
        let Some(kept) = programs.get_mut(dir) else {
            return Ok(false);
        };
        kept.folders = folders;
        self.save(&changing, &programs)?;
        Ok(true)
    }
}

fn places(parts: &Parts, before: &Places) -> Places {
    let names: Vec<&str> = parts.keys().map(String::as_str).collect();
    let at = |name: &String| names.binary_search(&name.as_str()).ok();
    let uses = parts.values().enumerate().flat_map(|(from, part)| {
        let needs = part.needs.iter().filter_map(at);
        needs.map(move |to| (from, to))
    });
    let uses: BTreeSet<_> = uses.collect();
    arrange(&names, &uses, before)
}

#[cfg(test)]
#[path = "code_places_tests.rs"]
mod tests;
