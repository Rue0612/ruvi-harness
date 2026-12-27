//! How much of the disk the agents' files take, in all projects.
//!
//! No service sees the files of another project (decision `0081`), so each
//! measures its own and tells the others in `<shared dir>/disk/<key>`.

use std::collections::BTreeSet;
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

use crate::shared::{SharedDir, names_in};
use crate::worktrees::project_key;

/// Directory under the shared one, with a file for each service.
const DISK_DIR: &str = "disk";
/// How a file ends, so one that is being written is told apart.
const FILE_SUFFIX: &str = ".bytes";

/// What each service told about its use.
#[derive(Clone, Debug)]
pub struct DiskUse {
    shared: SharedDir,
    /// The file of this service.
    own: String,
    measuring: Arc<Mutex<()>>,
}

impl DiskUse {
    /// For the service that keeps its files in `data_dir`.
    #[must_use]
    pub fn new(shared: &SharedDir, data_dir: &Path) -> Self {
        // One name for the folder, however it was written.
        let real = data_dir.canonicalize();
        let real = real.unwrap_or_else(|_| data_dir.to_path_buf());
        // Only the hash: the whole key can be as long as a name may be.
        let key = project_key(&real);
        let hash = key.rsplit('-').next().unwrap_or(&key);
        Self {
            shared: shared.clone(),
            own: format!("{hash}{FILE_SUFFIX}"),
            measuring: Arc::default(),
        }
    }

    /// Held from before the files are measured until the others are told, so
    /// that no older figure comes last.
    pub fn measuring(&self) -> MutexGuard<'_, ()> {
        self.measuring
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the others that this service uses `bytes`.
    ///
    /// # Errors
    /// When it can't be written.
    pub fn tell(&self, bytes: u64) -> io::Result<()> {
        let name = format!("{DISK_DIR}/{}", self.own);
        let bytes = bytes.to_string();
        if self.shared.read(&name).ok().flatten().as_deref() == Some(bytes.as_bytes()) {
            return Ok(());
        }
        let changing = self.shared.change()?;
        self.shared.write(&changing, &name, bytes.as_bytes())
    }

    /// Bytes that all other services use.
    ///
    /// # Errors
    /// When one of them can't be read: then nobody knows how much is left.
    pub fn elsewhere(&self) -> io::Result<u64> {
        let mut bytes: u64 = 0;
        for name in names_in(&self.shared, DISK_DIR)? {
            if name == self.own || !name.ends_with(FILE_SUFFIX) {
                continue;
            }
            let name = format!("{DISK_DIR}/{name}");
            let bad = |why: String| {
                let path = self.shared.path().join(&name);
                io::Error::other(format!("`{}` can't be read: {why}", path.display()))
            };
            let told = self
                .shared
                .read(&name)
                .map_err(|err| bad(err.to_string()))?;
            // Deleted since the list was read.
            let Some(told) = told else { continue };
            let told = String::from_utf8(told).ok().and_then(|t| t.parse().ok());
            bytes = bytes.saturating_add(told.ok_or_else(|| bad("it is no number".to_owned()))?);
        }
        Ok(bytes)
    }
}

/// Size of the blocks a file is counted in, on every Unix.
#[cfg(unix)]
const BLOCK_BYTES: u64 = 512;

/// Bytes that `dirs` and all in them take on the disk. Never follows a link,
/// and counts a file with several names once: Cargo's builds have many. What
/// can't be read, as a file that goes meanwhile, counts nothing.
#[must_use]
pub fn bytes_in(dirs: Vec<PathBuf>) -> u64 {
    let mut counted = Counted::default();
    let mut left = dirs;
    let mut bytes: u64 = 0;
    while let Some(dir) = left.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            // Of the link itself, not of what it leads to.
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            bytes = bytes.saturating_add(counted.new_bytes(&meta));
            if meta.is_dir() {
                left.push(entry.path());
            }
        }
    }
    bytes
}

/// The files with several names that were counted.
#[derive(Default)]
struct Counted(BTreeSet<(u64, u64)>);

impl Counted {
    #[cfg(unix)]
    fn new_bytes(&mut self, meta: &Metadata) -> u64 {
        let once = meta.is_dir() || meta.nlink() == 1 || self.0.insert((meta.dev(), meta.ino()));
        if once {
            meta.blocks().saturating_mul(BLOCK_BYTES)
        } else {
            0
        }
    }

    #[cfg(not(unix))]
    fn new_bytes(&mut self, meta: &Metadata) -> u64 {
        meta.len()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const FILE_BYTES: usize = 1 << 20;

    #[test]
    fn counts_each_file_once_and_follows_no_link() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, outside) = (tmp.path().join("in"), tmp.path().join("out"));
        std::fs::create_dir_all(dir.join("deep")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let file = dir.join("deep/file");
        for path in [&file, &outside.join("file")] {
            std::fs::write(path, vec![1; FILE_BYTES]).unwrap();
        }
        std::fs::hard_link(&file, dir.join("again")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();

        let file_bytes = u64::try_from(FILE_BYTES).unwrap();
        let bytes = bytes_in(vec![dir, tmp.path().join("missing")]);
        assert!((file_bytes..file_bytes * 2).contains(&bytes), "{bytes}");
    }

    #[test]
    fn each_service_knows_what_the_others_use() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = SharedDir::new(tmp.path());
        let of = |name: &str| DiskUse::new(&shared, Path::new(name));
        let (one, other) = (of("/data/projects/one"), of("/data/projects/two"));
        assert_eq!(one.elsewhere().unwrap(), 0);
        one.tell(5).unwrap();
        other.tell(70).unwrap();
        other.tell(7).unwrap();
        assert_eq!(one.elsewhere().unwrap(), 7);
        assert_eq!(other.elsewhere().unwrap(), 5);
        assert_eq!(of("/elsewhere/two").elsewhere().unwrap(), 12);

        // Then nobody knows how much is left.
        std::fs::write(tmp.path().join("disk/x.bytes"), "-1").unwrap();
        assert!(one.elsewhere().is_err());
    }

    #[test]
    fn a_folder_with_the_longest_name_is_told_about() {
        let tmp = tempfile::tempdir().unwrap();
        let shared = SharedDir::new(tmp.path());
        let of = |name: &str| DiskUse::new(&shared, &tmp.path().join(name.repeat(255)));
        of("d").tell(3).unwrap();
        of("e").tell(4).unwrap();
        assert_eq!(of("d").elsewhere().unwrap(), 4);
    }
}
