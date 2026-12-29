//! Shared owner-only filesystem helpers for `collective` and workspace crates.

use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::Path;
use std::sync::LazyLock;

/// Owner-only permissions for private directories on Unix (`rwx------`).
#[cfg(unix)]
pub const PRIVATE_DIR_MODE: u32 = 0o700;

/// Owner-only permissions for private files on Unix (`rw-------`).
#[cfg(unix)]
pub const PRIVATE_FILE_MODE: u32 = 0o600;

static PROCESS_TAG: LazyLock<String> =
    LazyLock::new(|| format!("{:016x}", RandomState::new().hash_one(())));

/// A part of a file name that is this process's own: random, only hex digits.
/// The process number would not do. In a sandbox it is the same at every
/// start, so it would name what a crash left.
#[must_use]
pub fn process_tag() -> &'static str {
    &PROCESS_TAG
}

/// Creates `dir` and its missing parents, enforcing owner-only (`0700`) permissions on Unix.
///
/// Refuses symlinks and non-directories with [`io::ErrorKind::InvalidInput`].
pub(crate) fn create_private_dir(dir: &Path) -> io::Result<()> {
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
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(PRIVATE_DIR_MODE);
            }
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
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(PRIVATE_DIR_MODE))?;
    }
    Ok(())
}

/// Returns [`OpenOptions`] configured to create owner-only files on Unix.
#[must_use]
pub fn private_options() -> OpenOptions {
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(PRIVATE_FILE_MODE);
    }
    opts
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn create_private_dir_creates_nested_directory_with_owner_only_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("a").join("b");
        create_private_dir(&nested).unwrap();
        assert!(nested.is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let parent_mode = fs::metadata(tmp.path().join("a"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let nested_mode = fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
            assert_eq!(parent_mode, PRIVATE_DIR_MODE);
            assert_eq!(nested_mode, PRIVATE_DIR_MODE);
        }
    }

    #[test]
    fn private_options_creates_file_with_owner_only_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secret.txt");
        let mut file = private_options()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(b"hello").unwrap();
        drop(file);

        assert_eq!(fs::read_to_string(&path).unwrap(), "hello");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, PRIVATE_FILE_MODE);
        }
    }

    #[test]
    fn create_private_dir_succeeds_for_existing_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("existing");
        fs::create_dir(&dir).unwrap();
        let marker = dir.join("keep.txt");
        fs::write(&marker, "ok").unwrap();

        create_private_dir(&dir).unwrap();
        assert!(dir.is_dir());
        assert_eq!(fs::read_to_string(&marker).unwrap(), "ok");
    }

    #[cfg(unix)]
    #[test]
    fn create_private_dir_tightens_existing_permissive_dir_to_0700() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("loose");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o755
        );

        create_private_dir(&dir).unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            PRIVATE_DIR_MODE
        );
    }

    #[cfg(unix)]
    #[test]
    fn create_private_dir_rejects_symlink_with_invalid_input() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let link = tmp.path().join("link");
        symlink(&target, &link).unwrap();

        let err = create_private_dir(&link).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        // Target directory permissions must remain untouched.
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn create_private_dir_rejects_regular_file_with_invalid_input() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("regular");
        fs::write(&file, b"data").unwrap();

        let err = create_private_dir(&file).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(&file).unwrap(), b"data");
    }
}
