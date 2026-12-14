//! Tests for `ruvi-harnessd`'s `0700` Unix socket + `SO_PEERCRED` boundary.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::thread;

use super::*;

#[test]
fn bind_hardens_permissions_verifies_same_uid_and_cleans_up_on_drop() {
    let tmp = tempfile::tempdir().unwrap();
    let sock_dir = tmp.path().join("run");
    fs::create_dir_all(&sock_dir).unwrap();
    // Start with overly permissive directory permissions to verify tightening.
    fs::set_permissions(&sock_dir, Permissions::from_mode(0o755)).unwrap();

    let sock_path = sock_dir.join(DEFAULT_SOCKET_NAME);
    let socket = DaemonSocket::bind(&sock_path).unwrap();

    let dir_mode = fs::metadata(&sock_dir).unwrap().permissions().mode() & 0o777;
    let file_mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, SOCKET_DIR_MODE);
    assert_eq!(file_mode, SOCKET_FILE_MODE);

    let client_path = sock_path.clone();
    let client = thread::spawn(move || UnixStream::connect(&client_path).unwrap());
    let (_server_stream, creds) = socket.accept_verified().unwrap();
    let _client_stream = client.join().unwrap();

    #[cfg(target_os = "linux")]
    {
        assert_eq!(creds.uid, Some(rustix::process::geteuid().as_raw()));
        assert_eq!(creds.pid, Some(i32::try_from(std::process::id()).unwrap()));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = creds;
    }

    // Binding again while active must fail instead of hijacking the socket.
    assert!(matches!(
        DaemonSocket::bind(&sock_path),
        Err(SocketError::AlreadyInUse(_))
    ));

    drop(socket);
    assert!(!sock_path.exists(), "socket file removed on clean drop");
}

#[test]
fn bind_refuses_to_overwrite_regular_files() {
    let tmp = tempfile::tempdir().unwrap();
    let regular = tmp.path().join("not-a-socket");
    fs::write(&regular, b"important").unwrap();
    assert!(matches!(
        DaemonSocket::bind(&regular),
        Err(SocketError::NotASocket(_))
    ));
    assert_eq!(fs::read(&regular).unwrap(), b"important");
}
