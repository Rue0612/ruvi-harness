//! The agent started last, which the home tab offers first (harness decision
//! `0022`). One line in the daemon's data directory, so it outlives the
//! daemon.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

/// The file, under the data directory.
const LAST_AGENT_FILE: &str = "last-agent";
/// Longest agent id read back, in bytes.
const MAX_ID_LEN: u64 = 256;

/// Remembers that agent `id` started.
pub(crate) fn save(data_dir: &Path, id: &str) -> io::Result<()> {
    fs::write(data_dir.join(LAST_AGENT_FILE), id)
}

/// The agent started last, if there is one. The caller checks that it is
/// still in the config.
pub(crate) fn load(data_dir: &Path) -> Option<String> {
    let path = data_dir.join(LAST_AGENT_FILE);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut id = String::new();
    let file = File::open(path).ok()?;
    file.take(MAX_ID_LEN).read_to_string(&mut id).ok()?;
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_one_saved_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), None);
        save(dir.path(), "claude").unwrap();
        save(dir.path(), "codex").unwrap();
        assert_eq!(load(dir.path()).as_deref(), Some("codex"));
    }
}
