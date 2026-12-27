//! On-disk persistence for [`TaskCapsule`]s under a configurable `--data-dir`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::capsule::{CapsuleError, TaskCapsule, validate_task_id};
use crate::private_fs::{create_private_dir, private_options, process_tag};

/// Subdirectory under `data_dir` storing serialized [`TaskCapsule`] files.
pub const CAPSULES_DIR: &str = "capsules";
/// File extension for capsule JSON files.
const CAPSULE_EXT: &str = "json";

/// Failure reading or writing the local `collective` store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Capsule validation failed.
    #[error(transparent)]
    Capsule(#[from] CapsuleError),
    /// Requested task capsule does not exist.
    #[error("no task capsule `{0}`")]
    NotFound(String),
    /// JSON encoding or decoding failed.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// Filesystem operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Persistent local store rooted at a user-chosen `--data-dir`.
#[derive(Clone, Debug)]
pub struct CollectiveStore {
    data_dir: PathBuf,
}

impl CollectiveStore {
    /// Opens (without creating directories yet) a store rooted at `data_dir`.
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }

    /// Root data directory of this store.
    #[must_use]
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Directory containing serialized task capsules.
    #[must_use]
    pub fn capsules_dir(&self) -> PathBuf {
        self.data_dir.join(CAPSULES_DIR)
    }

    /// Path of the capsule file for `task_id`.
    pub fn capsule_path(&self, task_id: &str) -> Result<PathBuf, CapsuleError> {
        validate_task_id(task_id)?;
        Ok(self.capsules_dir().join(format!("{task_id}.{CAPSULE_EXT}")))
    }

    /// Atomically persists `capsule` to disk under `data_dir`.
    pub fn save_capsule(&self, capsule: &TaskCapsule) -> Result<PathBuf, StoreError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

        capsule.validate()?;
        let dir = self.capsules_dir();
        create_private_dir(&dir)?;
        let path = self.capsule_path(&capsule.task_id)?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{}.{}.{seq}.tmp", capsule.task_id, process_tag()));
        let bytes = serde_json::to_vec_pretty(capsule)?;
        write_private_file(&tmp, &bytes)?;
        if let Err(err) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(StoreError::Io(err));
        }
        Ok(path)
    }

    /// Loads and validates the capsule for `task_id`.
    pub fn load_capsule(&self, task_id: &str) -> Result<TaskCapsule, StoreError> {
        let path = self.capsule_path(task_id)?;
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound(task_id.to_owned()));
            }
            Err(err) => return Err(StoreError::Io(err)),
        };
        let capsule: TaskCapsule = serde_json::from_slice(&bytes)?;
        capsule.validate()?;
        Ok(capsule)
    }

    /// Lists all valid task ids stored in [`Self::capsules_dir`], sorted.
    pub fn list_capsules(&self) -> Result<Vec<String>, StoreError> {
        let dir = self.capsules_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(StoreError::Io(err)),
        };
        let mut ids = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some(CAPSULE_EXT) {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && validate_task_id(stem).is_ok()
            {
                ids.push(stem.to_owned());
            }
        }
        ids.sort();
        Ok(ids)
    }
}

fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut file = private_options().write(true).create_new(true).open(path)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a sandbox every start has the same process number.
    #[test]
    fn what_a_crash_left_does_not_block_a_save() {
        let tmp = tempfile::tempdir().unwrap();
        let store = CollectiveStore::new(tmp.path());
        let capsule = TaskCapsule::new("task-1", "Split workspace").unwrap();
        fs::create_dir_all(store.capsules_dir()).unwrap();
        for seq in 0..64 {
            let left = format!(".task-1.{}.{seq}.tmp", std::process::id());
            fs::write(store.capsules_dir().join(left), "half").unwrap();
        }
        store.save_capsule(&capsule).unwrap();
    }

    #[test]
    fn save_load_and_list_capsules_under_custom_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let store = CollectiveStore::new(tmp.path().join("custom-data"));
        assert_eq!(store.list_capsules().unwrap(), [] as [String; 0]);

        let capsule = TaskCapsule::new("task-1", "Split workspace").unwrap();
        let path = store.save_capsule(&capsule).unwrap();
        assert!(path.starts_with(store.capsules_dir()));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            use crate::private_fs::{PRIVATE_DIR_MODE, PRIVATE_FILE_MODE};
            let dir_mode = fs::metadata(store.capsules_dir())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, PRIVATE_DIR_MODE);
            assert_eq!(file_mode, PRIVATE_FILE_MODE);
        }

        assert_eq!(store.load_capsule("task-1").unwrap(), capsule);
        assert_eq!(store.list_capsules().unwrap(), vec!["task-1"]);
        assert!(matches!(
            store.load_capsule("missing"),
            Err(StoreError::NotFound(_))
        ));
    }
}
