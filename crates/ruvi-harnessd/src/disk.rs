//! How much of the disk the agents' files take.

use std::collections::BTreeSet;
use std::fs::Metadata;
use std::path::PathBuf;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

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
}
