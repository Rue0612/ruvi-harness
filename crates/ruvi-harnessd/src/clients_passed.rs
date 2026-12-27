//! Clients that Ruvi's service passes, and how both end together.

use std::ffi::OsStr;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::{Close, Desk, SERVICES_ENV};
use crate::services::{Connections, Services};

/// Longest a daemon that left waits for Ruvi's service to close too, and for
/// its last clients to hear that it left.
const LAST_CLIENTS_WAIT: Duration = Duration::from_secs(5);
const LOOK_EVERY: Duration = Duration::from_millis(20);

pub(super) fn connect(services: &OsStr) -> Result<Services, String> {
    Services::connect(services).map_err(|err| {
        let path = services.display();
        format!("cannot reach Ruvi's service, {SERVICES_ENV}=`{path}`: {err}")
    })
}

pub(super) fn serve(services: Services, connections: Connections, desk: Desk) -> Close {
    eprintln!("ruvi-harnessd: taking connections from Ruvi's service");
    let limiter = desk.limiter.clone();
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
                eprintln!("ruvi-harnessd: {err}");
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
