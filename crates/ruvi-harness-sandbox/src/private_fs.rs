//! Owner-only private directory helpers.

#[cfg(unix)]
use std::fs::Permissions;
use std::fs::{self, DirBuilder};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;

/// Owner-only (`0700`) permissions enforced on private directories on Unix.
#[cfg(unix)]
pub const PRIVATE_DIR_MODE: u32 = 0o700;

/// Creates `dir` if missing and enforces owner-only (`0700`) permissions on Unix.
///
/// Refuses symlinks and non-directories with [`io::ErrorKind::InvalidInput`].
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory for private directory",
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut builder = DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(PRIVATE_DIR_MODE);
            builder.create(dir)?;
            let meta = fs::symlink_metadata(dir)?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory for private directory",
                ));
            }
        }
        Err(err) => return Err(err),
    }
    #[cfg(unix)]
    fs::set_permissions(dir, Permissions::from_mode(PRIVATE_DIR_MODE))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    use super::*;

    #[cfg(unix)]
    const PERMISSION_BITS: u32 = 0o777;

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & PERMISSION_BITS
    }

    #[test]
    fn creates_new_private_dir_with_0700_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("parent").join("child");
        ensure_private_dir(&nested).unwrap();
        assert!(nested.is_dir());
        #[cfg(unix)]
        assert_eq!(mode(&nested), PRIVATE_DIR_MODE);
    }

    #[cfg(unix)]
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

    #[cfg(unix)]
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
