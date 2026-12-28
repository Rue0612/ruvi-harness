//! The daemon's clients: Ruvi's service opens and checks each connection
//! outside the daemon's sandbox, and passes it in (decision `0082`). The
//! daemon itself never listens (decision `0083`).

use std::ffi::OsStr;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::SERVICES_ENV;

use crate::connection::{ConnectionLimiter, MAX_DAEMON_CONNECTIONS, serve_connection};
use crate::log::say;
use crate::services::{Connections, Services};
use crate::supervisor::Supervisor;

/// Longest a daemon that left waits for Ruvi's service to close too, and for
/// its last clients to hear that it left.
const LAST_CLIENTS_WAIT: Duration = Duration::from_secs(5);
const LOOK_EVERY: Duration = Duration::from_millis(20);

/// Lets in no client any more. For a daemon that left.
pub type Close = Box<dyn FnOnce()>;

/// The clients of a daemon, before any is let in.
#[derive(Debug)]
pub struct Clients {
    services: Services,
    connections: Connections,
}

/// Ruvi's service at `services`, the value of [`SERVICES_ENV`].
///
/// # Errors
/// When it isn't named or nobody answers there.
pub fn connect(services: Option<&OsStr>) -> Result<Services, String> {
    let Some(services) = services else {
        return Err("only Ruvi starts it: open a project in Ruvi".to_owned());
    };
    Services::connect(services).map_err(|err| {
        let path = services.display();
        format!("cannot reach Ruvi's service, {SERVICES_ENV}=`{path}`: {err}")
    })
}

impl Clients {
    /// Asks Ruvi's service for the clients. Those who come wait until
    /// [`Clients::serve`].
    ///
    /// # Errors
    /// When Ruvi's service is gone.
    pub fn take(services: Services) -> Result<Self, String> {
        let connections = services
            .take()
            .map_err(|err| format!("Ruvi's service is gone: {err}"))?;
        Ok(Self {
            services,
            connections,
        })
    }

    /// Lets clients in, each on its own thread.
    pub fn serve(self, supervisor: &Supervisor) -> Close {
        say("taking connections from Ruvi's service");
        let Self {
            services,
            connections,
        } = self;
        let limiter = ConnectionLimiter::new(MAX_DAEMON_CONNECTIONS);
        let desk = Desk {
            supervisor: supervisor.clone(),
            limiter: limiter.clone(),
        };
        // Says nothing: its end is dropped with the last connection taken.
        let (taking, taken) = mpsc::channel::<()>();
        thread::spawn(move || {
            take(connections, &desk);
            drop(taking);
        });
        Box::new(move || {
            let end = Instant::now() + LAST_CLIENTS_WAIT;
            services.close();
            // Those passed until now hear that nothing of theirs was done, so
            // they ask the next daemon.
            let _ = taken.recv_timeout(LAST_CLIENTS_WAIT);
            while limiter.waiting() > 0 && Instant::now() < end {
                thread::sleep(LOOK_EVERY);
            }
        })
    }
}

/// Serves connections until Ruvi's service closes. Nobody can reach the
/// daemon after that, so it stops.
fn take(mut connections: Connections, desk: &Desk) {
    // Also when this thread panics: the daemon would stay, and hear nobody.
    let _stops = StopsAtTheEnd(desk);
    loop {
        match connections.wait_for_next() {
            Ok(Some(stream)) => desk.serve(stream),
            Ok(None) => break,
            Err(err) => {
                say(&err.to_string());
                break;
            }
        }
    }
}

struct StopsAtTheEnd<'a>(&'a Desk);

impl Drop for StopsAtTheEnd<'_> {
    fn drop(&mut self) {
        self.0.supervisor.stop();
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
            say(&format!(
                "connection rejected: reached {MAX_DAEMON_CONNECTIONS} active connections"
            ));
            return;
        };
        let supervisor = self.supervisor.clone();
        let serve = move || serve_connection(&supervisor, stream, Some(place));
        // Without room for a thread only this client is lost.
        if let Err(err) = thread::Builder::new().spawn(serve) {
            say(&format!("connection rejected: {err}"));
        }
    }
}
