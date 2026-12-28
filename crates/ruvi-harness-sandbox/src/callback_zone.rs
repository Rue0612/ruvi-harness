//! The zone's side of [`callback`](crate::callback): from the daemon's
//! connection to the program that listens in the zone.

use std::io::{self, Read};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::thread;

use crate::callback::IO_TIMEOUT;
use crate::egress_bridge::relay_streams;

/// Answers the connections to `listener` until the process ends.
pub(crate) fn serve(listener: UnixListener) {
    thread::spawn(move || {
        for daemon in listener.incoming().flatten() {
            thread::spawn(move || drop(relay(daemon)));
        }
    });
}

fn relay(mut daemon: UnixStream) -> io::Result<()> {
    daemon.set_read_timeout(Some(IO_TIMEOUT))?;
    daemon.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut port = [0; 2];
    daemon.read_exact(&mut port)?;
    let port = u16::from_be_bytes(port);
    // A program that listens on `localhost` may take either.
    let loopback: [SocketAddr; 2] = [
        (Ipv4Addr::LOCALHOST, port).into(),
        (Ipv6Addr::LOCALHOST, port).into(),
    ];
    let program = TcpStream::connect(&loopback[..])?;
    program.set_read_timeout(Some(IO_TIMEOUT))?;
    program.set_write_timeout(Some(IO_TIMEOUT))?;
    relay_streams(daemon, program);
    Ok(())
}
