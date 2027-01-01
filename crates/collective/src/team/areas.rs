//! The areas of a project (decision `0032`): the permanent teams its map
//! shows, the files each one looks after, and the place each card keeps.
//!
//! Only the user sets them, but names and paths may come from a model's
//! suggestion, so they are checked all the same. Pure data and functions.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::plan::Item;

/// Most areas of a project: all are on one map.
pub const MAX_AREAS: usize = 40;
/// Most paths of an area.
pub const MAX_PATHS: usize = 100;
/// Longest name, in characters. It is the title of a card.
pub const MAX_NAME_CHARS: usize = 40;
/// How an area's id starts.
const ID_PREFIX: &str = "area-";
/// Longest key of a project, in bytes: it names a directory.
const MAX_PROJECT: usize = 255;
/// The first place on a map.
const FIRST_PLACE: u32 = 1;
/// The last number a card can be put at: more than any map has cards.
pub const MAX_PLACE: u32 = 256;

/// The other project of a team of two (decision `0153`). Each project has an
/// area of its own for its half.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Partner {
    /// The harness's key of that project: its name and a hash of its path.
    pub project: String,
    /// The id of the area there, in the project that joined the other's
    /// team. The one that began it doesn't know it.
    #[serde(default)]
    pub team: Option<String>,
}

impl Partner {
    /// Whether the harness names a project and a team like that.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        let number = |id: &str| id.strip_prefix(ID_PREFIX).map(str::parse::<u64>);
        (1..=MAX_PROJECT).contains(&self.project.len())
            && self.project.chars().all(plain)
            && (self.team.as_deref()).is_none_or(|id| matches!(number(id), Some(Ok(_))))
    }
}

/// An area of a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    /// Its id, never given twice in a project.
    pub id: String,
    /// What the user calls it.
    pub name: String,
    /// The files and directories it looks after.
    pub paths: Vec<Item>,
    /// Its place on the project's map, the same while it exists.
    pub place: u32,
    /// Whether that place was picked for it, not just the lowest free one.
    #[serde(default)]
    pub chosen: bool,
    /// The other project, when the team works on two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<Partner>,
}

/// An area as the user wants it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WantedArea {
    /// That of an area that exists, or `None` for a new one.
    #[serde(default)]
    pub id: Option<String>,
    /// What the user calls it.
    pub name: String,
    /// The files and directories it looks after.
    #[serde(default)]
    pub paths: Vec<Item>,
    /// The other project, when the team works on two.
    #[serde(default)]
    pub with: Option<Partner>,
}

/// Why the areas can't be like that.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AreaError {
    #[error("a project has at most {MAX_AREAS} teams, each with at most {MAX_PATHS} paths")]
    TooMany,
    #[error("a team's name has 1 to {MAX_NAME_CHARS} characters, with no space at its ends")]
    Name,
    #[error("two teams have the name `{0}`")]
    SameName(String),
    #[error("a team has files and directories, and `{0}` is a symbol")]
    Symbol(Item),
    #[error("two teams have the path `{0}`")]
    SamePath(Item),
    #[error("the project has no such team")]
    Unknown,
    #[error("the team `{0}` still has a goal on the map")]
    InUse(String),
    #[error("the other project of the team `{0}` is not one that the harness names")]
    Partner(String),
    #[error("the two projects of the team `{0}` are the same one")]
    OwnProject(String),
    #[error("two teams are the other half of one team")]
    SamePartner,
}

/// The areas of one project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Areas {
    /// How many there were, so no id comes back.
    count: u64,
    list: Vec<Area>,
}

impl Areas {
    /// Every area, in the user's order.
    #[must_use]
    pub fn list(&self) -> &[Area] {
        &self.list
    }

    /// The area `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Area> {
        self.list.iter().find(|area| area.id == id)
    }

    /// The area that looks after the file `path`: the one that names it, or
    /// else its closest directory.
    #[must_use]
    pub fn of(&self, path: &str) -> Option<&Area> {
        let closest = |area: &Area| {
            let holding = area.paths.iter().filter(|item| holds(item.path(), path));
            holding.map(|item| item.path().len()).max()
        };
        let areas = self
            .list
            .iter()
            .filter_map(|area| Some((closest(area)?, area)));
        areas.max_by_key(|(len, _)| *len).map(|(_, area)| area)
    }

    /// These areas made like `wanted`. Those that stay keep their id and
    /// place. `in_use` has the ids of areas with a goal, which can't go, and
    /// `taken` the places other cards have on the same map.
    ///
    /// # Errors
    ///
    /// What is wrong with `wanted`.
    pub fn changed(
        &self,
        wanted: Vec<WantedArea>,
        in_use: &BTreeSet<String>,
        mut taken: BTreeSet<u32>,
    ) -> Result<Self, AreaError> {
        check(&wanted)?;
        let mut stay = BTreeSet::new();
        for id in wanted.iter().filter_map(|area| area.id.as_deref()) {
            // Named twice is as wrong as not there.
            if !stay.insert(id) || self.get(id).is_none() {
                return Err(AreaError::Unknown);
            }
        }
        let gone = |area: &&Area| in_use.contains(&area.id) && !stay.contains(area.id.as_str());
        if let Some(area) = self.list.iter().find(gone) {
            return Err(AreaError::InUse(area.name.clone()));
        }
        // A goal is shared with the project it began with.
        let moves = |area: &&WantedArea| {
            let old = area.id.as_deref().and_then(|id| self.get(id));
            old.is_some_and(|old| in_use.contains(&old.id) && old.with != area.with)
        };
        if let Some(area) = wanted.iter().find(moves) {
            return Err(AreaError::InUse(area.name.clone()));
        }
        let kept = self.list.iter().filter(|a| stay.contains(a.id.as_str()));
        taken.extend(kept.map(|area| area.place));

        let mut count = self.count;
        let list = wanted.into_iter().map(|area| {
            let old = area.id.as_deref().and_then(|id| self.get(id));
            let (id, place, chosen) = if let Some(old) = old {
                (old.id.clone(), old.place, old.chosen)
            } else {
                count += 1;
                let id = format!("{ID_PREFIX}{count}");
                (id, take_place(&mut taken), false)
            };
            Area {
                id,
                name: area.name,
                paths: area.paths,
                place,
                chosen,
                with: area.with,
            }
        });
        let list = list.collect();
        Ok(Self { count, list })
    }
}

impl Areas {
    /// These areas with those in `places` put there, which is then their
    /// picked place.
    ///
    /// # Errors
    ///
    /// When there is no area of one of the ids.
    pub fn moved(&self, places: &BTreeMap<String, u32>) -> Result<Self, AreaError> {
        if places.keys().any(|id| self.get(id).is_none()) {
            return Err(AreaError::Unknown);
        }
        let mut moved = self.clone();
        for area in &mut moved.list {
            if let Some(&place) = places.get(&area.id) {
                (area.place, area.chosen) = (place, true);
            }
        }
        Ok(moved)
    }
}

/// How many files areas look after.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FileCounts {
    /// For each area, how many each of its paths has, in the same order.
    pub areas: Vec<Vec<usize>>,
    /// Files that no area has.
    pub none: usize,
}

/// Counts `files` in `areas`, each in the closest path that holds it, as in
/// [`Areas::of`].
///
/// # Errors
///
/// What is wrong with `areas`, as in [`Areas::changed`].
pub fn count_files<'a>(
    areas: &[WantedArea],
    files: impl IntoIterator<Item = &'a str>,
) -> Result<FileCounts, AreaError> {
    check(areas)?;
    let mut counts = FileCounts {
        areas: areas.iter().map(|area| vec![0; area.paths.len()]).collect(),
        none: 0,
    };
    let mut owners = BTreeMap::new();
    for (at, area) in areas.iter().enumerate() {
        for (path, item) in area.paths.iter().enumerate() {
            owners.insert(item.path(), (at, path));
        }
    }
    for file in files {
        let mut parents = std::iter::successors(Some(file), |path| Some(path.rsplit_once('/')?.0));
        match parents.find_map(|path| owners.get(path)) {
            Some(&(area, path)) => counts.areas[area][path] += 1,
            None => counts.none += 1,
        }
    }
    Ok(counts)
}

/// Takes the lowest place that is free on a map.
pub fn take_place(taken: &mut BTreeSet<u32>) -> u32 {
    let mut place = FIRST_PLACE;
    while !taken.insert(place) {
        place += 1;
    }
    place
}

/// Whether `path` is `held` or in it.
fn holds(held: &str, path: &str) -> bool {
    path.strip_prefix(held)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn check(wanted: &[WantedArea]) -> Result<(), AreaError> {
    if wanted.len() > MAX_AREAS || wanted.iter().any(|area| area.paths.len() > MAX_PATHS) {
        return Err(AreaError::TooMany);
    }
    let (mut names, mut paths) = (BTreeSet::new(), BTreeSet::new());
    let mut halves = BTreeSet::new();
    for area in wanted {
        let length = area.name.chars().count();
        if length == 0 || length > MAX_NAME_CHARS || area.name.trim() != area.name {
            return Err(AreaError::Name);
        }
        if !names.insert(area.name.to_lowercase()) {
            return Err(AreaError::SameName(area.name.clone()));
        }
        if let Some(with) = &area.with {
            if !with.is_valid() {
                return Err(AreaError::Partner(area.name.clone()));
            }
            if with.team.is_some() && !halves.insert(with) {
                return Err(AreaError::SamePartner);
            }
        }
        for path in &area.paths {
            if path.symbol().is_some() {
                return Err(AreaError::Symbol(path.clone()));
            }
            if !paths.insert(path) {
                return Err(AreaError::SamePath(path.clone()));
            }
        }
    }
    Ok(())
}
