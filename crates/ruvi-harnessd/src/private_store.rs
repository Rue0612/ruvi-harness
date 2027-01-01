//! Atomic private-file writes on disk.

use std::io;
use std::path::Path;

use collective::private_fs::write_atomic_private;

/// Suffix added to a temporary file before it takes the place of the target.
pub(crate) const NEW_SUFFIX: &str = ".new";

/// Writes the file `name` of the private directory `dir` whole or not at all.
///
/// # Errors
///
/// When it can't be written.
pub(crate) fn write_whole(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    write_atomic_private(&dir.join(name), bytes)
}

#[cfg(test)]
mod tests {
    use std::fs;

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
