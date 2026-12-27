//! Tests for Unix sockets at paths longer than a socket's address.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;

use super::*;

const NAME: &str = "s.sock";
/// The longest name a directory may have, in bytes.
const LONGEST_NAME: usize = 255;

/// Sends a byte from a new client of `path` to `listener`.
fn reaches(listener: &UnixListener, path: &Path) {
    connect(path).unwrap().write_all(b"!").unwrap();
    let mut seen = Vec::new();
    let (mut stream, _) = listener.accept().unwrap();
    stream.read_to_end(&mut seen).unwrap();
    assert_eq!(seen, b"!");
}

#[test]
fn a_short_path_works_as_always() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join(NAME);
    reaches(&bind(&path).unwrap(), &path);
}

#[test]
fn a_path_that_cannot_work_says_so() {
    let path = Path::new("/run").join("s".repeat(LONGEST_NAME));
    let wanted = format!(
        "too long for this system ({} bytes)",
        path.as_os_str().len()
    );
    for err in [
        check_path(&path).unwrap_err(),
        bind(&path).unwrap_err(),
        connect(&path).unwrap_err(),
    ] {
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert!(err.to_string().contains(&wanted), "{err}");
    }
}

#[test]
fn cleanup_stale_socket_ignores_missing_path() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("missing.sock");
    cleanup_stale_socket(&missing).unwrap();
}

#[test]
fn cleanup_stale_socket_rejects_non_socket() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("regular");
    fs::write(&file, b"keep").unwrap();
    assert!(matches!(
        cleanup_stale_socket(&file),
        Err(StaleSocketError::NotASocket)
    ));
    assert_eq!(fs::read(&file).unwrap(), b"keep");

    let link = tmp.path().join("link.sock");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(matches!(
        cleanup_stale_socket(&link),
        Err(StaleSocketError::NotASocket)
    ));
    assert!(fs::symlink_metadata(&link).is_ok());
}

#[test]
fn cleanup_stale_socket_rejects_active_socket() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("active.sock");
    let _listener = bind(&path).unwrap();
    assert!(matches!(
        cleanup_stale_socket(&path),
        Err(StaleSocketError::AlreadyInUse)
    ));
    assert!(path.exists());
}

#[test]
fn cleanup_stale_socket_removes_dead_socket() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("stale.sock");
    let listener = bind(&path).unwrap();
    drop(listener);
    assert!(path.exists());

    cleanup_stale_socket(&path).unwrap();
    assert!(!path.exists());
}

#[cfg(target_os = "linux")]
mod long_paths {
    use std::fs;
    use std::os::unix::fs::{FileTypeExt, symlink};
    use std::path::PathBuf;

    use super::*;

    /// A directory in `parent` with the longest name one may have.
    fn long_dir(parent: &Path) -> PathBuf {
        let dir = parent.join("d".repeat(LONGEST_NAME));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn the_socket_is_where_its_path_says() {
        let tmp = tempfile::tempdir().unwrap();
        let path = long_dir(&long_dir(tmp.path())).join(NAME);
        assert!(std::os::unix::net::SocketAddr::from_pathname(&path).is_err());
        assert_eq!(connect(&path).unwrap_err().kind(), ErrorKind::NotFound);
        let listener = bind(&path).unwrap();
        assert!(fs::metadata(&path).unwrap().file_type().is_socket());
        assert_eq!(bind(&path).unwrap_err().kind(), ErrorKind::AddrInUse);
        reaches(&listener, &path);
        drop(listener);
        let err = connect(&path).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::ConnectionRefused);
    }

    /// Who puts a link there must not choose where the socket goes.
    #[test]
    fn a_directory_that_is_a_link_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let (real, link) = (tmp.path().join("real"), long_dir(tmp.path()).join("link"));
        fs::create_dir(&real).unwrap();
        symlink(&real, &link).unwrap();
        let _listener = bind(&real.join(NAME)).unwrap();
        connect(&link.join(NAME)).unwrap_err();
        bind(&link.join("new.sock")).unwrap_err();
        assert!(!real.join("new.sock").exists());
    }
}
