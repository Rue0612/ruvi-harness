//! Atomic private-file writes on disk.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use collective::private_fs::private_options;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
