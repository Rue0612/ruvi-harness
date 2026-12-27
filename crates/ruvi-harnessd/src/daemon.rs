//! The daemon's process: takes the data, serves its socket and leaves
//! cleanly (decision `0074`). Also `ruvi-harnessd stop`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::unix_socket;
use serde_json::json;

use crate::client::{ClientError, DaemonClient};
use crate::connection::{ConnectionLimiter, MAX_DAEMON_CONNECTIONS, serve_connection};
use crate::daemon_lock::DaemonLock;
use crate::lifetime::UNUSED_GRACE;
use crate::service_dirs::ServiceDirs;
use crate::shared::SharedDir;
use crate::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use crate::supervisor::{METHOD_NOT_FOUND, Supervisor};
use crate::trusted_config::load_trusted_config;

/// How often chats and teams not used for `saved_chats_days` are looked for.
const TIDY_EVERY: Duration = Duration::from_secs(60 * 60);
/// Longest `stop` waits. More than the daemon takes to leave.
const STOP_WAIT: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// Longest `stop` waits for one answer. What listens there may be no daemon.
const ANSWER_WAIT: Duration = Duration::from_secs(5);
/// How often the daemon looks whether clients still find its socket.
const SOCKET_EVERY: Duration = Duration::from_secs(1);

/// What the daemon starts with.
#[derive(Debug)]
pub struct Options {
    /// Its folders and the user's config.
    pub dirs: ServiceDirs,
    /// The socket, or none for the one in `data_dir`.
    pub socket: Option<PathBuf>,
    /// Ends once no Ruvi is open and nothing is at work.
    pub exit_when_unused: bool,
}

/// The socket of the daemon that has `data_dir`.
fn socket_of(data_dir: &Path, socket: Option<PathBuf>) -> PathBuf {
    socket.unwrap_or_else(|| data_dir.join(DEFAULT_SOCKET_NAME))
}

/// Serves requests until the daemon has to leave.
///
/// # Errors
/// Why it can't start, for the user.
pub fn serve(options: Options) -> Result<(), String> {
    let Options {
        dirs:
            ServiceDirs {
                data: data_dir,
                shared,
                config,
            },
        socket,
        exit_when_unused,
    } = options;
    // Fail closed: this file is trusted policy, so a malformed one must
    // never silently become default policy.
    let trusted =
        load_trusted_config(&config).map_err(|err| format!("{err} (in {})", config.display()))?;
    let socket_path = socket_of(&data_dir, socket);
    let answers = || unix_socket::connect(&socket_path).is_ok();
    // Held until the process ends, so nothing of this daemon still writes
    // when the next one reads.
    let lock = DaemonLock::take(&data_dir, answers).map_err(|err| err.to_string())?;
    let listener =
        DaemonSocket::bind(&socket_path).map_err(|err| format!("cannot bind socket: {err}"))?;
    let listener = Arc::new(listener);
    let supervisor = Supervisor::with_shared(data_dir, SharedDir::new(&shared), trusted)
        .with_config_file(config);
    // Before any client can ask: only now this daemon has the socket.
    supervisor.bring_teams_back();
    let telling = supervisor.clone();
    thread::spawn(move || telling.keep_telling());
    let tidying = supervisor.clone();
    thread::spawn(move || {
        loop {
            tidying.tidy_chats();
            tidying.tidy_teams();
            thread::sleep(TIDY_EVERY);
        }
    });
    eprintln!("ruvi-harnessd: listening on {}", listener.path().display());
    let (accepting, serving) = (Arc::clone(&listener), supervisor.clone());
    thread::spawn(move || accept(&accepting, &serving));
    let (watched, watching) = (Arc::clone(&listener), supervisor.clone());
    thread::spawn(move || {
        while watched.is_in_place() {
            thread::sleep(SOCKET_EVERY);
        }
        // Nobody can reach it any more, not even to stop it.
        eprintln!("ruvi-harnessd: its socket is gone, so it ends");
        watching.life.stop();
    });
    let why = supervisor.wait_for_end(exit_when_unused, UNUSED_GRACE);
    supervisor.leave(why);
    listener.remove();
    // The process ends here with threads that still hold what they use, so
    // the kernel gives the lock back, never this function.
    std::mem::forget(lock);
    Ok(())
}

fn accept(listener: &DaemonSocket, supervisor: &Supervisor) {
    let limiter = ConnectionLimiter::new(MAX_DAEMON_CONNECTIONS);
    loop {
        let (stream, _creds) = match listener.accept_verified() {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("ruvi-harnessd: connection rejected: {err}");
                continue;
            }
        };
        let Some(place) = limiter.try_acquire() else {
            eprintln!(
                "ruvi-harnessd: connection rejected: reached {MAX_DAEMON_CONNECTIONS} active connections"
            );
            continue;
        };
        let client_sup = supervisor.clone();
        thread::spawn(move || serve_connection(&client_sup, stream, Some(place)));
    }
}

/// Stops the daemon of `data_dir` and waits until its process is done with
/// the data. No daemon is fine too. One whose socket was deleted ends by
/// itself, and only the lock on the directory says that it did.
///
/// # Errors
/// Why one may still run, for the user.
pub fn stop(data_dir: &Path, socket: Option<PathBuf>) -> Result<(), String> {
    let client = DaemonClient::new(socket_of(data_dir, socket));
    let start = Instant::now();
    loop {
        // Asked each time: a daemon that is starting has no socket yet.
        if is_too_old(&client) {
            return Err("the daemon that runs is too old for `stop`; end its process".into());
        }
        let free = DaemonLock::is_free(data_dir)
            .map_err(|err| format!("cannot tell whether a daemon runs: {err}"))?;
        if free && unix_socket::connect(client.socket_path()).is_err() {
            return Ok(());
        }
        if start.elapsed() >= STOP_WAIT {
            return Err("the daemon still runs; end its process".into());
        }
        thread::sleep(LOOK_EVERY);
    }
}

/// Asks the daemon to stop, and answers whether it doesn't know how. Anything
/// else says nothing: it hears, leaves already or isn't there. Only the lock
/// and the socket tell which.
fn is_too_old(client: &DaemonClient) -> bool {
    let (tell, told) = mpsc::channel();
    let client = client.clone();
    thread::spawn(move || tell.send(client.call("daemon/stop", &json!({}))));
    matches!(
        told.recv_timeout(ANSWER_WAIT),
        Ok(Err(ClientError::DaemonError { code, .. })) if code == METHOD_NOT_FOUND
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only something that took the place of the socket does that.
    #[test]
    fn a_socket_that_never_answers_does_not_hold_a_stop() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("d.sock");
        let _silent = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let start = Instant::now();
        assert!(!is_too_old(&DaemonClient::new(path)));
        assert!(start.elapsed() < STOP_WAIT / 2);
    }
}
