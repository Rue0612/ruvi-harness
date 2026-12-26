//! The goals of teams on disk, so a team goes on after the daemon started
//! again (decision `0033`).
//!
//! `<data dir>/teams/<goal id>.json` holds one goal: its plan, with the code
//! of the judging tests, and who did what. Only the user can read it, and no
//! sandbox sees it. It is written at every change, so the time of the file is
//! when the goal was used last.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use collective::private_fs::private_options;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Directory under the data directory that holds the goals.
const TEAMS_DIR: &str = "teams";
/// The one that holds the plans that wait for the user.
const DRAFTS_DIR: &str = "team-drafts";
/// How the file of a goal ends.
const FILE_SUFFIX: &str = ".json";
/// What a new file adds to its name, before it takes the place of the old one.
const NEW_SUFFIX: &str = ".new";
/// One day.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The files of every goal.
#[derive(Clone, Debug)]
pub struct TeamFiles {
    dir: PathBuf,
    /// Days one is kept after its last change. None is written with `0`.
    days: u32,
}

impl TeamFiles {
    /// The files under `data_dir`, each kept for `days` after its last
    /// change.
    #[must_use]
    pub fn new(data_dir: &Path, days: u32) -> Self {
        Self {
            dir: data_dir.join(TEAMS_DIR),
            days,
        }
    }

    /// The files of the plans that wait for the user, kept as long.
    #[must_use]
    pub fn drafts(&self) -> Self {
        Self {
            dir: self.dir.with_file_name(DRAFTS_DIR),
            days: self.days,
        }
    }

    /// Writes the goal whole or not at all.
    ///
    /// # Errors
    ///
    /// When its file can't be written.
    pub fn save(&self, id: &str, goal: &impl Serialize) -> io::Result<()> {
        if self.days == 0 {
            return Ok(());
        }
        let name = format!("{id}{FILE_SUFFIX}");
        write_whole(&self.dir, &name, &serde_json::to_vec(goal)?)
    }

    /// Deletes the goal, when it is there.
    ///
    /// # Errors
    ///
    /// When its file can't be deleted.
    pub fn delete(&self, id: &str) -> io::Result<()> {
        for suffix in [NEW_SUFFIX, ""] {
            match fs::remove_file(self.dir.join(format!("{id}{FILE_SUFFIX}{suffix}"))) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
        Ok(())
    }

    /// The ids that have a file, with how to read each goal.
    ///
    /// # Errors
    ///
    /// When the directory can't be read.
    pub fn load<T: DeserializeOwned>(&self) -> io::Result<Vec<(String, io::Result<T>)>> {
        let read = |path: &Path| Ok(serde_json::from_slice(&fs::read(path)?)?);
        let goals = self.paths()?.into_iter().filter_map(|path| {
            let id = path.file_name()?.to_str()?.strip_suffix(FILE_SUFFIX)?;
            Some((id.to_owned(), read(&path)))
        });
        Ok(goals.collect())
    }

    /// Deletes every file that did not change for the days it is kept, also
    /// a damaged one, and returns the ids of the goals.
    ///
    /// # Errors
    ///
    /// When a file can't be deleted.
    pub fn tidy(&self) -> io::Result<Vec<String>> {
        let mut gone = Vec::new();
        for path in self.paths()? {
            let changed = fs::symlink_metadata(&path)?.modified()?;
            // One from the future was just changed.
            let age = SystemTime::now()
                .duration_since(changed)
                .unwrap_or_default();
            if age < DAY.saturating_mul(self.days) {
                continue;
            }
            fs::remove_file(&path)?;
            let name = path.file_name().and_then(|name| name.to_str());
            gone.extend(name.and_then(|name| name.strip_suffix(FILE_SUFFIX).map(str::to_owned)));
        }
        Ok(gone)
    }

    fn paths(&self) -> io::Result<Vec<PathBuf>> {
        match fs::read_dir(&self.dir) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            entries => entries?.map(|entry| Ok(entry?.path())).collect(),
        }
    }
}

/// Writes the file `name` of the private directory `dir` whole or not at all.
///
/// # Errors
///
/// When it can't be written.
pub fn write_whole(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    ensure_private_dir(dir)?;
    let new = dir.join(format!("{name}{NEW_SUFFIX}"));
    let mut file = private_options()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(new, dir.join(name))
}
