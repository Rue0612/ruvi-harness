//! Atomic private-file writes and locked JSON stores on disk.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::private_fs::private_options;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Suffix added to a temporary file before it takes the place of the target.
pub(crate) const NEW_SUFFIX: &str = ".new";

/// Writes the file `name` of the private directory `dir` whole or not at all.
///
/// # Errors
///
/// When it can't be written.
pub(crate) fn write_whole(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    ensure_private_dir(dir)?;
    let new = dir.join(format!("{name}{NEW_SUFFIX}"));
    let mut file = private_options()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(new, dir.join(name))
}

/// A value kept in a private JSON file behind a mutex.
#[derive(Clone, Debug)]
pub(crate) struct JsonStore<T> {
    dir: PathBuf,
    file: &'static str,
    saved: Arc<Mutex<T>>,
}

impl<T: Default + DeserializeOwned> JsonStore<T> {
    /// Loads `file` under `dir`. A missing file starts at [`Default::default`];
    /// an unreadable or damaged file reports its error to `on_error` and also
    /// falls back to [`Default::default`].
    #[must_use]
    pub(crate) fn new(dir: &Path, file: &'static str, on_error: impl FnOnce(io::Error)) -> Self {
        let saved = read(&dir.join(file)).unwrap_or_else(|err| {
            on_error(err);
            T::default()
        });
        Self {
            dir: dir.to_path_buf(),
            file,
            saved: Arc::new(Mutex::new(saved)),
        }
    }
}

impl<T> JsonStore<T> {
    /// Locks the cached value, recovering from poison.
    pub(crate) fn lock(&self) -> MutexGuard<'_, T> {
        // Only whole values are put in it, so a panic leaves it usable.
        self.saved.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: Clone + PartialEq + Serialize> JsonStore<T> {
    /// Applies `change` and atomically persists the value when it changed.
    ///
    /// # Errors
    ///
    /// When it can't be written, and then nothing changes.
    pub(crate) fn change(&self, change: impl FnOnce(&mut T)) -> io::Result<()> {
        let mut saved = self.lock();
        let mut new = saved.clone();
        change(&mut new);
        if new != *saved {
            write_whole(&self.dir, self.file, &serde_json::to_vec(&new)?)?;
            *saved = new;
        }
        Ok(())
    }
}

fn read<T: Default + DeserializeOwned>(path: &Path) -> io::Result<T> {
    match fs::read(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        bytes => Ok(serde_json::from_slice(&bytes?)?),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use serde::Deserialize;

    use super::*;

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct Sample {
        value: u32,
    }

    #[test]
    fn write_whole_atomically_replaces_file_with_private_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("private");

        write_whole(&dir, "state.json", b"first").unwrap();
        assert_eq!(fs::read(dir.join("state.json")).unwrap(), b"first");
        assert!(!dir.join(format!("state.json{NEW_SUFFIX}")).exists());

        write_whole(&dir, "state.json", b"second").unwrap();
        assert_eq!(fs::read(dir.join("state.json")).unwrap(), b"second");
        assert!(!dir.join(format!("state.json{NEW_SUFFIX}")).exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(dir.join("state.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }

    #[test]
    fn json_store_defaults_on_missing_and_falls_back_on_damaged_json() {
        let tmp = tempfile::tempdir().unwrap();
        let reported = Cell::new(false);
        let store: JsonStore<Sample> = JsonStore::new(tmp.path(), "sample.json", |_| {
            reported.set(true);
        });
        assert!(!reported.get());
        assert_eq!(*store.lock(), Sample::default());

        fs::write(tmp.path().join("sample.json"), b"{not json").unwrap();
        let damaged: JsonStore<Sample> = JsonStore::new(tmp.path(), "sample.json", |_| {
            reported.set(true);
        });
        assert!(reported.get());
        assert_eq!(*damaged.lock(), Sample::default());
    }

    #[test]
    fn json_store_noop_change_skips_disk_write() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sample.json");
        let store: JsonStore<Sample> = JsonStore::new(tmp.path(), "sample.json", |_| {
            panic!("missing file should not report an error");
        });

        store.change(|_| {}).unwrap();
        assert!(!path.exists(), "no-op change must not create the file");

        store.change(|s| s.value = 42).unwrap();
        assert!(path.exists());
        assert_eq!(
            serde_json::from_slice::<Sample>(&fs::read(&path).unwrap()).unwrap(),
            Sample { value: 42 }
        );

        // Replace on disk with a sentinel; a no-op change must skip rewriting it.
        fs::write(&path, b"sentinel").unwrap();
        store.change(|s| s.value = 42).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"sentinel");
    }
}
