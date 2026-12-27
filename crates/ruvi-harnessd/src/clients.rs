//! Where the daemon's clients come from: its own socket, or Ruvi's service,
//! which checks them outside the daemon's sandbox (decision `0079`). Never
//! both, and never the first because the second doesn't work.

use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ruvi_harness_sandbox::unix_socket;

use crate::connection::{ConnectionLimiter, MAX_DAEMON_CONNECTIONS, serve_connection};
use crate::socket::DaemonSocket;
use crate::supervisor::Supervisor;

#[cfg(target_os = "linux")]
#[path = "clients_passed.rs"]
mod passed;

/// Names the socket of Ruvi's service. Set, the daemon never listens itself.
pub const SERVICES_ENV: &str = "RUVI_SERVICES";

/// How often the daemon looks whether clients still find its own socket.
const SOCKET_EVERY: Duration = Duration::from_secs(1);

/// Where clients come from, before any is let in.
#[derive(Debug)]
pub enum Source {
    /// The daemon's own socket, at this path.
    Own(PathBuf),
    /// Ruvi's service.
    #[cfg(target_os = "linux")]
    Ruvi(crate::services::Services),
}

impl Source {
    /// Ruvi's service at `services`, if it is named. Else the daemon's own
    /// socket: `own`, or the `usual` one.
    ///
    /// # Errors
    /// When Ruvi's service is named but can't be used.
    pub fn new(
        services: Option<OsString>,
        own: Option<PathBuf>,
        usual: PathBuf,
    ) -> Result<Self, String> {
        let Some(services) = services else {
            return Ok(Self::Own(own.unwrap_or(usual)));
        };
        if own.is_some() {
            return Err(format!("`--socket` can't be used with {SERVICES_ENV}"));
        }
        #[cfg(target_os = "linux")]
        return passed::connect(&services).map(Self::Ruvi);
        #[cfg(not(target_os = "linux"))]
        return Err(format!("{SERVICES_ENV}={} needs Linux", services.display()));
    }

    /// Whether another daemon answers here. One of Ruvi's service can't be
    /// asked.
    #[must_use]
    pub fn answers(&self) -> bool {
        match self {
            Self::Own(path) => unix_socket::connect(path).is_ok(),
            #[cfg(target_os = "linux")]
            Self::Ruvi(_) => false,
        }
    }

    /// Takes the own socket, or asks Ruvi's service for the clients. Those
    /// who come wait until [`Clients::serve`].
    ///
    /// # Errors
    /// Why it can't, for the user.
    pub fn open(self) -> Result<Clients, String> {
        Ok(match self {
            Self::Own(path) => {
                let socket = DaemonSocket::bind(&path);
                let socket = socket.map_err(|err| format!("cannot bind socket: {err}"))?;
                Clients::Own(Arc::new(socket))
            }
            #[cfg(target_os = "linux")]
            Self::Ruvi(services) => {
                let connections = services
                    .take()
                    .map_err(|err| format!("Ruvi's service is gone: {err}"))?;
                Clients::Ruvi(services, connections)
            }
        })
    }
}

/// Where clients come from. Nothing can fail any more.
#[derive(Debug)]
pub enum Clients {
    /// The daemon's own socket.
    Own(Arc<DaemonSocket>),
    /// Ruvi's service.
    #[cfg(target_os = "linux")]
    Ruvi(crate::services::Services, crate::services::Connections),
}

/// Lets in no client any more. For a daemon that left.
pub type Close = Box<dyn FnOnce()>;

impl Clients {
    /// Lets clients in, each on its own thread.
    pub fn serve(self, supervisor: &Supervisor) -> Close {
        let desk = Desk {
            supervisor: supervisor.clone(),
            limiter: ConnectionLimiter::new(MAX_DAEMON_CONNECTIONS),
        };
        match self {
            Self::Own(socket) => {
                eprintln!("ruvi-harnessd: listening on {}", socket.path().display());
                let accepting = Arc::clone(&socket);
                let (watched, watching) = (Arc::clone(&socket), supervisor.clone());
                thread::spawn(move || accept(&accepting, &desk));
                thread::spawn(move || {
                    while watched.is_in_place() {
                        thread::sleep(SOCKET_EVERY);
                    }
                    // Nobody can reach it any more, not even to stop it.
                    eprintln!("ruvi-harnessd: its socket is gone, so it ends");
                    watching.stop();
                });
                Box::new(move || socket.remove())
            }
            #[cfg(target_os = "linux")]
            Self::Ruvi(services, connections) => passed::serve(services, connections, desk),
        }
    }
}

fn accept(socket: &DaemonSocket, desk: &Desk) {
    loop {
        match socket.accept_verified() {
            Ok((stream, _creds)) => desk.serve(stream),
            Err(err) => eprintln!("ruvi-harnessd: connection rejected: {err}"),
        }
    }
}

/// Serves the clients that were let in.
struct Desk {
    supervisor: Supervisor,
    limiter: ConnectionLimiter,
}

impl Desk {
    fn serve(&self, stream: UnixStream) {
        let Some(place) = self.limiter.try_acquire() else {
            eprintln!(
                "ruvi-harnessd: connection rejected: reached {MAX_DAEMON_CONNECTIONS} active connections"
            );
            return;
        };
        let supervisor = self.supervisor.clone();
        let serve = move || serve_connection(&supervisor, stream, Some(place));
        // Without room for a thread only this client is lost.
        if let Err(err) = thread::Builder::new().spawn(serve) {
            eprintln!("ruvi-harnessd: connection rejected: {err}");
        }
    }
}
