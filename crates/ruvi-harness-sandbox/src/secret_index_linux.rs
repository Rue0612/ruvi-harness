//! Linux `inotify` implementation backing [`super::WorktreeSecretIndex`].

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;

use crate::env_guards::{is_secret_env_name, secret_env_files};
use crate::path_guard::PathEscapeError;
use crate::zone_specs::{SandboxError, WORKTREE_DOT_GIT};

/// Events watched on every indexed directory. `DONT_FOLLOW` and `ONLYDIR`
/// guarantee we never follow a symlink when registering a watch.
const WATCH_FLAGS: WatchFlags = WatchFlags::CREATE
    .union(WatchFlags::DELETE)
    .union(WatchFlags::MOVED_FROM)
    .union(WatchFlags::MOVED_TO)
    .union(WatchFlags::ATTRIB)
    .union(WatchFlags::DELETE_SELF)
    .union(WatchFlags::MOVE_SELF)
    .union(WatchFlags::ONLYDIR)
    .union(WatchFlags::DONT_FOLLOW);

/// Stack buffer size for non-blocking `inotify` event reads.
const READ_BUF_BYTES: usize = 8192;

/// Internal mutable state protected by [`super::WorktreeSecretIndex`]'s mutex.
#[derive(Debug, Default)]
pub(super) struct State {
    pub(super) active: Option<ActiveIndex>,
    #[cfg(test)]
    pub(super) full_scans: u64,
    #[cfg(test)]
    pub(super) incremental_drains: u64,
    #[cfg(test)]
    pub(super) force_overflow_once: bool,
    #[cfg(test)]
    pub(super) force_enospc: bool,
}

#[derive(Debug)]
pub(super) struct ActiveIndex {
    fd: OwnedFd,
    wd_to_path: HashMap<i32, PathBuf>,
    path_to_wd: HashMap<PathBuf, i32>,
    secrets: BTreeMap<PathBuf, bool>,
}

enum WatchFail {
    Fallback,
    Error(SandboxError),
}

enum DrainAction {
    Continue,
    NeedFullRescan,
}

impl State {
    pub(super) fn secret_env_files(
        &mut self,
        worktree: &Path,
    ) -> Result<Vec<(PathBuf, bool)>, SandboxError> {
        #[cfg(test)]
        let force_enospc = self.force_enospc;
        #[cfg(not(test))]
        let force_enospc = false;

        if let Some(active) = self.active.as_mut() {
            #[cfg(test)]
            let force_overflow = std::mem::take(&mut self.force_overflow_once);
            #[cfg(not(test))]
            let force_overflow = false;

            match active.drain_events(worktree, force_overflow, force_enospc) {
                Ok(DrainAction::Continue) => {
                    #[cfg(test)]
                    {
                        self.incremental_drains += 1;
                    }
                    return Ok(active.snapshot());
                }
                Ok(DrainAction::NeedFullRescan) => {
                    self.active = None;
                }
                Err(err) => {
                    // Reset so subsequent launches cannot fail open if the
                    // bad state persists without a new inotify event.
                    self.active = None;
                    return Err(err);
                }
            }
        }

        #[cfg(test)]
        {
            self.full_scans += 1;
        }
        match ActiveIndex::build(worktree, force_enospc) {
            Ok(active) => {
                let result = active.snapshot();
                self.active = Some(active);
                Ok(result)
            }
            Err(WatchFail::Error(err)) => Err(err),
            Err(WatchFail::Fallback) => secret_env_files(worktree),
        }
    }
}

impl ActiveIndex {
    fn build(worktree: &Path, force_enospc: bool) -> Result<Self, WatchFail> {
        let flags = CreateFlags::NONBLOCK | CreateFlags::CLOEXEC;
        let fd = inotify::init(flags).map_err(|_| WatchFail::Fallback)?;
        let mut index = Self {
            fd,
            wd_to_path: HashMap::new(),
            path_to_wd: HashMap::new(),
            secrets: BTreeMap::new(),
        };
        index.scan_subtree(worktree, worktree, force_enospc)?;
        Ok(index)
    }

    fn snapshot(&self) -> Vec<(PathBuf, bool)> {
        self.secrets
            .iter()
            .map(|(path, &is_dir)| (path.clone(), is_dir))
            .collect()
    }

    /// Registers a watch on each directory **before** calling `fs::read_dir`
    /// on it so concurrent creations cannot slip between listing and watching.
    fn scan_subtree(
        &mut self,
        worktree: &Path,
        root: &Path,
        force_enospc: bool,
    ) -> Result<(), WatchFail> {
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            if !self.register_watch(&dir, dir == worktree, force_enospc)? {
                continue;
            }
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    self.remove_watch_for_path(&dir);
                    continue;
                }
                Err(err) => return Err(WatchFail::Error(SandboxError::Io(err))),
            };
            for entry in entries {
                let entry = entry.map_err(|err| WatchFail::Error(SandboxError::Io(err)))?;
                let kind = match entry.file_type() {
                    Ok(kind) => kind,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(WatchFail::Error(SandboxError::Io(err))),
                };
                let name = entry.file_name();
                let secret = name.to_str().is_some_and(is_secret_env_name);
                if secret && kind.is_symlink() && dir == worktree {
                    return Err(WatchFail::Error(SandboxError::PathEscape(
                        PathEscapeError::EscapesRoot {
                            candidate: entry.path(),
                            root: worktree.to_path_buf(),
                        },
                    )));
                }
                if secret && !kind.is_symlink() {
                    self.secrets.insert(entry.path(), kind.is_dir());
                } else if kind.is_dir() && name != WORKTREE_DOT_GIT {
                    pending.push(entry.path());
                }
            }
        }
        Ok(())
    }

    /// Returns `Ok(true)` if the directory is watched and should be read,
    /// `Ok(false)` if it vanished or is no longer a directory.
    fn register_watch(
        &mut self,
        dir: &Path,
        is_worktree_root: bool,
        force_enospc: bool,
    ) -> Result<bool, WatchFail> {
        let res = if force_enospc {
            Err(Errno::NOSPC)
        } else {
            inotify::add_watch(&self.fd, dir, WATCH_FLAGS)
        };
        match res {
            Ok(wd) => {
                if let Some(old_path) = self.wd_to_path.insert(wd, dir.to_path_buf())
                    && old_path != dir
                {
                    self.path_to_wd.remove(&old_path);
                }
                self.path_to_wd.insert(dir.to_path_buf(), wd);
                Ok(true)
            }
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => {
                if is_worktree_root {
                    // Do not keep an unwatched root cached; fall back so
                    // absent worktrees match stateless behavior.
                    Err(WatchFail::Fallback)
                } else {
                    Ok(false)
                }
            }
            Err(err @ (Errno::ACCESS | Errno::PERM)) => {
                Err(WatchFail::Error(SandboxError::Io(io::Error::from(err))))
            }
            Err(_) => Err(WatchFail::Fallback),
        }
    }

    fn drain_events(
        &mut self,
        worktree: &Path,
        force_overflow: bool,
        force_enospc: bool,
    ) -> Result<DrainAction, SandboxError> {
        if force_overflow {
            return Ok(DrainAction::NeedFullRescan);
        }
        let mut buf = [MaybeUninit::<u8>::uninit(); READ_BUF_BYTES];
        loop {
            let mut reader = inotify::Reader::new(&self.fd, &mut buf);
            let mut pending_events = Vec::new();
            loop {
                match reader.next() {
                    Ok(event) => {
                        let name = event
                            .file_name()
                            .map(|cstr| OsStr::from_bytes(cstr.to_bytes()).to_os_string());
                        pending_events.push((event.wd(), event.events(), name));
                        if reader.is_buffer_empty() {
                            break;
                        }
                    }
                    Err(Errno::AGAIN) => break,
                    Err(Errno::INTR) => {}
                    Err(_) => return Ok(DrainAction::NeedFullRescan),
                }
            }
            if pending_events.is_empty() {
                return Ok(DrainAction::Continue);
            }
            for (wd, flags, name) in pending_events {
                if matches!(
                    self.apply_event(worktree, wd, flags, name.as_deref(), force_enospc)?,
                    DrainAction::NeedFullRescan
                ) {
                    return Ok(DrainAction::NeedFullRescan);
                }
            }
        }
    }

    fn apply_event(
        &mut self,
        worktree: &Path,
        wd: i32,
        flags: ReadFlags,
        name: Option<&OsStr>,
        force_enospc: bool,
    ) -> Result<DrainAction, SandboxError> {
        if flags.intersects(ReadFlags::QUEUE_OVERFLOW | ReadFlags::UNMOUNT) {
            return Ok(DrainAction::NeedFullRescan);
        }
        if flags.contains(ReadFlags::IGNORED) {
            if let Some(old_path) = self.wd_to_path.remove(&wd)
                && self.path_to_wd.get(&old_path) == Some(&wd)
            {
                self.path_to_wd.remove(&old_path);
            }
            return Ok(DrainAction::Continue);
        }
        let Some(dir) = self.wd_to_path.get(&wd).cloned() else {
            return Ok(DrainAction::Continue);
        };
        let Some(name) = name else {
            return self.apply_self_event(worktree, &dir, flags);
        };
        self.apply_child_event(worktree, &dir, name, flags, force_enospc)
    }

    fn apply_self_event(
        &mut self,
        worktree: &Path,
        dir: &Path,
        flags: ReadFlags,
    ) -> Result<DrainAction, SandboxError> {
        if flags.intersects(ReadFlags::DELETE_SELF | ReadFlags::MOVE_SELF) {
            if dir == worktree {
                return Ok(DrainAction::NeedFullRescan);
            }
            self.remove_subtree(dir);
            return Ok(DrainAction::Continue);
        }
        if flags.contains(ReadFlags::ATTRIB) {
            verify_dir_readable(dir)?;
        }
        Ok(DrainAction::Continue)
    }

    fn apply_child_event(
        &mut self,
        worktree: &Path,
        dir: &Path,
        name: &OsStr,
        flags: ReadFlags,
        force_enospc: bool,
    ) -> Result<DrainAction, SandboxError> {
        let child = dir.join(name);
        let is_dir_flag = flags.contains(ReadFlags::ISDIR);
        if flags.contains(ReadFlags::ATTRIB) && is_dir_flag && name != WORKTREE_DOT_GIT {
            verify_dir_readable(&child)?;
        }
        if flags.intersects(ReadFlags::DELETE | ReadFlags::MOVED_FROM) {
            self.secrets.remove(&child);
            if is_dir_flag || self.path_to_wd.contains_key(&child) {
                self.remove_subtree(&child);
            }
        }
        if flags.intersects(ReadFlags::CREATE | ReadFlags::MOVED_TO) {
            return self.handle_entry_added(worktree, dir, name, &child, force_enospc);
        }
        Ok(DrainAction::Continue)
    }

    fn handle_entry_added(
        &mut self,
        worktree: &Path,
        dir: &Path,
        name: &OsStr,
        child: &Path,
        force_enospc: bool,
    ) -> Result<DrainAction, SandboxError> {
        let meta = match fs::symlink_metadata(child) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.secrets.remove(child);
                return Ok(DrainAction::Continue);
            }
            Err(err) => return Err(SandboxError::Io(err)),
        };
        let kind = meta.file_type();
        let secret = name.to_str().is_some_and(is_secret_env_name);
        if secret && kind.is_symlink() && dir == worktree {
            return Err(SandboxError::PathEscape(PathEscapeError::EscapesRoot {
                candidate: child.to_path_buf(),
                root: worktree.to_path_buf(),
            }));
        }
        if secret && !kind.is_symlink() {
            if kind.is_dir() {
                self.remove_subtree(child);
            }
            self.secrets.insert(child.to_path_buf(), kind.is_dir());
        } else if kind.is_dir() && name != WORKTREE_DOT_GIT {
            match self.scan_subtree(worktree, child, force_enospc) {
                Ok(()) => {}
                Err(WatchFail::Error(err)) => return Err(err),
                Err(WatchFail::Fallback) => return Ok(DrainAction::NeedFullRescan),
            }
        } else {
            self.secrets.remove(child);
        }
        Ok(DrainAction::Continue)
    }

    fn remove_watch_for_path(&mut self, dir: &Path) {
        if let Some(wd) = self.path_to_wd.remove(dir) {
            self.wd_to_path.remove(&wd);
            let _ = inotify::remove_watch(&self.fd, wd);
        }
    }

    fn remove_subtree(&mut self, root: &Path) {
        let stale_paths: Vec<PathBuf> = self
            .path_to_wd
            .keys()
            .filter(|path| path.starts_with(root))
            .cloned()
            .collect();
        for path in stale_paths {
            self.remove_watch_for_path(&path);
        }
        self.secrets.retain(|path, _| !path.starts_with(root));
    }
}

fn verify_dir_readable(dir: &Path) -> Result<(), SandboxError> {
    match fs::read_dir(dir) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(SandboxError::Io(err)),
    }
}
