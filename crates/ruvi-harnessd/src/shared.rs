//! The folder that the services of all projects share (decision `0081`): the
//! limits the user chose, what was spent, the places of agents and commands,
//! the models and the login.
//!
//! Each service runs in a sandbox of its own and sees only its project, so
//! this folder is the one way from one to another. What is read here may come
//! from a service that was taken over: no link is followed, nothing but a
//! plain file is opened, and only so much of it is read.

use std::fmt::Display;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::MetadataExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use collective::private_fs::private_options;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::file_lock::{FileLock, FileLockError};

/// Locked while something here changes.
const LOCK_FILE: &str = "lock";
/// Longest wait for it. Who has it only writes a small file, but may be
/// stopped, and then the others must not hang with it.
const LONGEST_WAIT: Duration = Duration::from_secs(5);
/// How often a lock is taken again whose file was replaced meanwhile.
const LOCK_TRIES: usize = 8;
/// What a new file adds to its name, before it takes the place of the old one.
const NEW_SUFFIX: &str = ".new";
/// Longest file read here, in bytes.
const MAX_BYTES: u64 = 1024 * 1024;

/// The shared folder.
#[derive(Clone, Debug)]
pub struct SharedDir(Arc<Path>);

/// The right to change what is shared, until it is dropped.
#[derive(Debug)]
pub struct Changing {
    _lock: FileLock,
}

impl SharedDir {
    /// The one at `dir`. Nothing is made before the first change.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self(dir.into())
    }

    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Waits until no other service changes anything here.
    ///
    /// # Errors
    /// When that takes too long, or the system can't lock.
    pub fn change(&self) -> io::Result<Changing> {
        self.change_within(LONGEST_WAIT)
    }

    /// Like [`Self::change`], waiting no longer than `wait`.
    ///
    /// # Errors
    /// As there. [`io::ErrorKind::TimedOut`] when only the wait was too long.
    pub fn change_within(&self, wait: Duration) -> io::Result<Changing> {
        ensure_private_dir(&self.0)?;
        let path = self.0.join(LOCK_FILE);
        for _ in 0..LOCK_TRIES {
            let file = open_or_make(&path)?;
            let id = id_of(&file.metadata()?);
            let lock = FileLock::wait(file, wait).map_err(|err| match err {
                FileLockError::Taken => io::Error::new(
                    io::ErrorKind::TimedOut,
                    "another project's service holds it for too long",
                ),
                FileLockError::Io(err) => err,
            })?;
            // One that was deleted keeps nobody out.
            if fs::symlink_metadata(&path).is_ok_and(|now| id_of(&now) == id) {
                return Ok(Changing { _lock: lock });
            }
        }
        Err(io::Error::other("its lock is replaced all the time"))
    }

    /// The file `name`, or `None` when there is none.
    ///
    /// # Errors
    /// When it is no plain file, too long, or can't be read.
    pub fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let file = match open_plain(&self.0.join(name), OpenOptions::new().read(true)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            file => file?,
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_BYTES) {
            return Err(invalid("it is too long"));
        }
        Ok(Some(bytes))
    }

    /// `err` of reading the file `name`, with what the user can do.
    pub(crate) fn unreadable(&self, name: &str, err: &io::Error) -> io::Error {
        let path = self.0.join(name);
        let mut why = format!("`{}` can't be read: {err}", path.display());
        // Anything else may pass, and then the file is still good.
        let damaged = [io::ErrorKind::InvalidData, io::ErrorKind::UnexpectedEof];
        if damaged.contains(&err.kind()) {
            why.push_str("; delete it to start it again");
        }
        io::Error::new(err.kind(), why)
    }

    /// Writes the file `name` whole or not at all. The caller has the lock.
    ///
    /// # Errors
    /// When it can't be written.
    pub fn write(&self, _changing: &Changing, name: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.0.join(name);
        path.parent().map_or(Ok(()), ensure_private_dir)?;
        let new = self.0.join(format!("{name}{NEW_SUFFIX}"));
        // What a crash left. A link there is removed, never written through.
        match fs::remove_file(&new) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        let mut file = private_options().create_new(true).write(true).open(&new)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(new, path)
    }
}

/// Says `text` in the daemon's log. When that can't be written, as on a full
/// disk, nothing else may fail with it.
pub(crate) fn say(text: impl Display) {
    let _ = writeln!(io::stderr(), "ruvi-harnessd: {text}");
}

/// The plain file at `path`, made when it is missing. An error names it.
pub(crate) fn open_or_make(path: &Path) -> io::Result<File> {
    let made = private_options().create_new(true).write(true).open(path);
    let file = match made {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            open_plain(path, private_options().write(true))
        }
        made => made,
    };
    file.map_err(|err| {
        let why = format!("`{}` can't be used: {err}", path.display());
        io::Error::new(err.kind(), why)
    })
}

/// Opens `path` only when it is a plain file itself, no link to one. A pipe
/// there never makes the caller wait.
pub(crate) fn open_plain(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    let seen = fs::symlink_metadata(path)?;
    if !seen.is_file() {
        return Err(invalid("it is no plain file"));
    }
    #[cfg(target_os = "linux")]
    options.custom_flags(
        (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK)
            .bits()
            .cast_signed(),
    );
    let file = options.open(path)?;
    // Swapped between the two looks, or replaced by a new one: either way
    // only a plain file is used.
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(invalid("it is no plain file"))
    }
}

fn id_of(meta: &fs::Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

/// A value in one file, which every service reads and changes.
#[derive(Debug)]
pub struct SharedValue<T> {
    dir: SharedDir,
    name: &'static str,
    known: Arc<Mutex<Known<T>>>,
}

impl<T> Clone for SharedValue<T> {
    fn clone(&self) -> Self {
        Self {
            dir: self.dir.clone(),
            name: self.name,
            known: Arc::clone(&self.known),
        }
    }
}

/// What this service read last.
#[derive(Debug)]
struct Known<T> {
    value: T,
    /// Whether `value` was ever read, and is no guess.
    read: bool,
    /// Whether the user was told that the file can't be read.
    told: bool,
}

impl<T: Clone + Default + PartialEq + Serialize + DeserializeOwned> SharedValue<T> {
    /// The one in the file `name` of `dir`.
    #[must_use]
    pub fn new(dir: &SharedDir, name: &'static str) -> Self {
        let known = Known {
            value: T::default(),
            read: false,
            told: false,
        };
        Self {
            dir: dir.clone(),
            name,
            known: Arc::new(Mutex::new(known)),
        }
    }

    fn known(&self) -> MutexGuard<'_, Known<T>> {
        // Only whole values are put in it, so a panic leaves it usable.
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self) -> io::Result<T> {
        match self.dir.read(self.name)? {
            Some(bytes) => Ok(serde_json::from_slice(&bytes)?),
            None => Ok(T::default()),
        }
    }

    /// Fails when the file can't be read and never could.
    fn look(&self, known: &mut Known<T>) -> io::Result<()> {
        match self.read() {
            Ok(value) => {
                known.value = value;
                known.read = true;
                known.told = false;
                Ok(())
            }
            Err(err) => {
                let err = self.dir.unreadable(self.name, &err);
                if !known.told {
                    say(format_args!("{err}. Until then what it said last counts"));
                }
                known.told = true;
                if known.read { Ok(()) } else { Err(err) }
            }
        }
    }

    /// What the file says now. One that can't be read says what it said last.
    #[must_use]
    pub fn get(&self) -> T {
        let mut known = self.known();
        // Said in the log.
        let _ = self.look(&mut known);
        known.value.clone()
    }

    /// Like [`Self::get`], for what must not be guessed.
    ///
    /// # Errors
    /// When the file can't be read and never could.
    pub fn sure(&self) -> io::Result<T> {
        let mut known = self.known();
        self.look(&mut known)?;
        Ok(known.value.clone())
    }

    /// Changes it for every service.
    ///
    /// # Errors
    /// When it can't be written, or what it says now isn't known. Then
    /// nothing changes.
    pub fn change(&self, change: impl FnOnce(&mut T)) -> io::Result<()> {
        let changing = self.dir.change()?;
        let mut known = self.known();
        self.look(&mut known)?;
        let mut new = known.value.clone();
        change(&mut new);
        if new != known.value || known.told {
            let bytes = serde_json::to_vec(&new)?;
            self.dir.write(&changing, self.name, &bytes)?;
            *known = Known {
                value: new,
                read: true,
                told: false,
            };
        }
        Ok(())
    }
}

/// The names in the folder `name` of `dir`; none when it is missing.
///
/// # Errors
/// When it can't be read.
pub(crate) fn names_in(dir: &SharedDir, name: &str) -> io::Result<Vec<String>> {
    let path: PathBuf = dir.path().join(name);
    let entries = match fs::read_dir(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    entries
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
