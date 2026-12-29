//! The agent started last, in any project, which the home tab offers first
//! (harness decision `0022`). One line in the shared folder, so it outlives
//! the daemon.

use std::io;

use crate::shared::SharedDir;

/// The file, in the shared folder.
const LAST_AGENT_FILE: &str = "last-agent";

/// Remembers that agent `id` started.
pub(crate) fn save(dir: &SharedDir, id: &str) -> io::Result<()> {
    let changing = dir.change()?;
    dir.write(&changing, LAST_AGENT_FILE, id.as_bytes())
}

/// The agent started last, if there is one. The caller checks that it is
/// still in the config.
pub(crate) fn load(dir: &SharedDir) -> Option<String> {
    String::from_utf8(dir.read(LAST_AGENT_FILE).ok()??).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_one_saved_comes_back() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = SharedDir::new(tmp.path());
        assert_eq!(load(&dir), None);
        save(&dir, "claude").unwrap();
        save(&dir, "codex").unwrap();
        assert_eq!(load(&dir).as_deref(), Some("codex"));
    }
}
