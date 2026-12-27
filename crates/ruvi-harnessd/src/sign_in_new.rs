//! How a new login takes the place of the old one (harness ADR `0058`).
//!
//! The provider's program writes it in `new`. A sign-in that worked renames
//! that to `ready` in one step, and from then on the new login is never lost:
//! who changes the login next moves it to where the agents read it, also after
//! a crash in the middle.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use crate::chats::remove_tree;
use crate::shared::{open_plain, say};

/// What the provider's program writes until the user is signed in.
const NEW_DIR: &str = "new";
/// A whole login, on its way to where it is kept.
const READY_DIR: &str = "ready";

/// The directory where the provider's program writes a new login. It is
/// deleted with this: a login that nobody finished may work all the same.
#[derive(Debug)]
pub(crate) struct NewLogin {
    dir: PathBuf,
    ready: PathBuf,
}

impl Drop for NewLogin {
    fn drop(&mut self) {
        if let Err(err) = clear(&self.dir) {
            say(format_args!("can't delete {}: {err}", self.dir.display()));
        }
    }
}

impl NewLogin {
    /// An empty one in `dir`, the login's own.
    pub(crate) fn make(dir: &Path) -> io::Result<Self> {
        clear_new(dir)?;
        let new = Self {
            dir: dir.join(NEW_DIR),
            ready: dir.join(READY_DIR),
        };
        ensure_private_dir(&new.dir)?;
        Ok(new)
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// From here on it is the login. `file` is the one that signs in. Nothing
    /// may wait to be moved already.
    pub(crate) fn make_ready(self, file: &str) -> io::Result<()> {
        // The program may have closed its own directory.
        ensure_private_dir(&self.dir)?;
        if !is_file(&self.dir.join(file)) {
            let why = format!("the driver left no file `{file}`");
            return Err(io::Error::new(io::ErrorKind::NotFound, why));
        }
        for file in files(&self.dir)? {
            open_plain(&file, OpenOptions::new().read(true))?.sync_all()?;
        }
        sync(&self.dir)?;
        fs::rename(&self.dir, &self.ready)?;
        self.ready.parent().map_or(Ok(()), sync)
    }
}

/// Deletes in `dir` what a daemon left that died during a sign-in.
pub(crate) fn clear_new(dir: &Path) -> io::Result<()> {
    clear(&dir.join(NEW_DIR))
}

/// Whether a login in `dir` still has to be moved.
pub(crate) fn waits(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(READY_DIR)).is_ok()
}

/// Moves the login that waits in `dir`, if one does, to `kept`. Only its plain
/// files: the program wrote them, and it isn't trusted. Nobody else may touch
/// the login meanwhile.
pub(crate) fn settle(dir: &Path, kept: &Path, file: &str) -> io::Result<()> {
    if !waits(dir) {
        return Ok(());
    }
    let ready = dir.join(READY_DIR);
    let mut files = files(&ready)?;
    // The one that signs in goes last.
    files.sort_by_key(|path| path.file_name() == Some(file.as_ref()));
    for from in files {
        let Some(name) = from.file_name() else {
            continue;
        };
        let to = kept.join(name);
        if fs::symlink_metadata(&to).is_ok_and(|there| there.is_dir()) {
            remove_tree(&to)?;
        }
        fs::rename(&from, &to)?;
    }
    sync(kept)?;
    // The login is in its place, so the rest must not stop who needs it.
    if let Err(err) = clear(&ready) {
        say(format_args!("can't delete {}: {err}", ready.display()));
    }
    Ok(())
}

/// The plain files in `dir`.
fn files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let paths = fs::read_dir(dir)?.map(|entry| Ok(entry?.path()));
    let paths: io::Result<Vec<_>> = paths.collect();
    Ok(paths?.into_iter().filter(|path| is_file(path)).collect())
}

/// Whether `path` is a plain file, and no link to one.
fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|there| there.is_file())
}

fn sync(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

fn clear(dir: &Path) -> io::Result<()> {
    match remove_tree(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        cleared => cleared,
    }
}
