//! Shared owner-only filesystem helpers for `collective` and workspace crates.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Owner-only permissions for private directories on Unix (`rwx------`).
#[cfg(unix)]
pub const PRIVATE_DIR_MODE: u32 = 0o700;

/// Owner-only permissions for private files on Unix (`rw-------`).
#[cfg(unix)]
pub const PRIVATE_FILE_MODE: u32 = 0o600;

static PROCESS_TAG: LazyLock<String> =
    LazyLock::new(|| format!("{:016x}", RandomState::new().hash_one(())));

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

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

/// Atomically writes `bytes` to `path` with owner-only (`0600`) file permissions
/// inside an owner-only (`0700`) parent directory on Unix.
///
/// Writes to a unique hidden temporary file created with `create_new(true)`,
/// calls [`fs::File::sync_all`], renames it over `path`, and deletes the
/// temporary file on any write, sync, or rename error.
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_private_with(path, |file| file.write_all(bytes))
}

/// Atomically writes a private file at `path` by streaming output into `write_fn`.
///
/// Ensures the parent directory exists with owner-only (`0700`) permissions on
/// Unix, creates a unique hidden temporary file with `create_new(true)` and
/// `0600` permissions, invokes `write_fn`, calls [`fs::File::sync_all`], drops
/// the handle, and renames the temporary file onto `path`. Best-effort removes
/// the temporary file if any step fails.
pub fn write_atomic_private_with<F>(path: &Path, write_fn: F) -> io::Result<()>
where
    F: FnOnce(&mut fs::File) -> io::Result<()>,
{
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "atomic write path has no file name",
        )
    })?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = OsString::from(".");
    tmp_name.push(file_name);
    tmp_name.push(format!(".{}.{seq}.tmp", process_tag()));
    let tmp = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            create_private_dir(parent)?;
            parent.join(tmp_name)
        }
        _ => PathBuf::from(tmp_name),
    };

    let mut file = private_options().write(true).create_new(true).open(&tmp)?;
    let written = write_fn(&mut file).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = written {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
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

    #[test]
    fn write_atomic_private_creates_private_dirs_and_replaces_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("nested").join("private");
        let path = dir.join("state.json");

        write_atomic_private(&path, b"first").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        write_atomic_private(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, PRIVATE_DIR_MODE);
            assert_eq!(file_mode, PRIVATE_FILE_MODE);
        }
    }

    #[test]
    fn write_atomic_private_with_streams_chunks() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("stream.log");

        write_atomic_private_with(&path, |file| {
            file.write_all(b"line 1\n")?;
            file.write_all(b"line 2\n")
        })
        .unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "line 1\nline 2\n");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn write_atomic_private_coexists_with_crash_leftovers() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("data.json.new"), b"stale").unwrap();
        for seq in 0..8 {
            let leftover = format!(".data.json.{}.{seq}.tmp", std::process::id());
            fs::write(dir.join(leftover), b"half").unwrap();
        }

        let path = dir.join("data.json");
        write_atomic_private(&path, b"fresh").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"fresh");
    }

    #[test]
    fn write_atomic_private_with_cleans_temp_file_on_write_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("out");
        let path = dir.join("keep.json");
        write_atomic_private(&path, b"original").unwrap();

        let err = write_atomic_private_with(&path, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("simulated disk full"))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert_eq!(fs::read(&path).unwrap(), b"original");
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec!["keep.json"]);
    }

    #[test]
    fn write_atomic_private_cleans_temp_file_on_rename_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("out");
        let target_dir = dir.join("blocked");
        fs::create_dir_all(&target_dir).unwrap();

        let err = write_atomic_private(&target_dir, b"payload").unwrap_err();
        assert!(err.raw_os_error().is_some());
        assert!(target_dir.is_dir());
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec!["blocked"]);
    }

    #[test]
    fn write_atomic_private_rejects_path_without_file_name() {
        let err = write_atomic_private(Path::new("/"), b"x").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_private_rejects_symlink_parent() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = tmp.path().join("link");
        symlink(&real, &link).unwrap();

        let err = write_atomic_private(&link.join("file.txt"), b"secret").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read_dir(&real).unwrap().count(), 0);
    }
}
