//! Owner-only private directory helpers, delegated to
//! `ruvi_plugin_sdk::unix_socket`.

#![cfg(unix)]

pub use ruvi_plugin_sdk::unix_socket::{PRIVATE_DIR_MODE, ensure_private_dir};

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::io;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;

    use super::*;

    const PERMISSION_BITS: u32 = 0o777;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & PERMISSION_BITS
    }

    #[test]
    fn creates_new_private_dir_with_0700_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("parent").join("child");
        ensure_private_dir(&nested).unwrap();
        assert!(nested.is_dir());
        assert_eq!(mode(&nested), PRIVATE_DIR_MODE);
    }

    #[test]
    fn tightens_existing_permissive_dir_to_0700() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("loose");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();
        assert_eq!(mode(&dir), 0o755);

        ensure_private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), PRIVATE_DIR_MODE);
    }

    #[test]
    fn rejects_symlink_with_invalid_input() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, Permissions::from_mode(0o755)).unwrap();
        let link = tmp.path().join("link");
        symlink(&target, &link).unwrap();

        let err = ensure_private_dir(&link).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        // Target directory permissions must remain untouched.
        assert_eq!(mode(&target), 0o755);
    }

    #[test]
    fn rejects_regular_file_with_invalid_input() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("regular");
        fs::write(&file, b"data").unwrap();

        let err = ensure_private_dir(&file).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(&file).unwrap(), b"data");
    }
}
