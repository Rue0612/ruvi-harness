//! Lets the daemon reach a program that listens on the loopback of its zone,
//! for a sign-in whose answer comes from the user's browser.
//!
//! The zone shares no network with the computer, so the trampoline leaves a
//! Unix socket. A connection to it starts with the port, in two bytes.

use std::io::{self, Write};
use std::os::unix::net::UnixStream;
#[cfg(any(target_os = "linux", test))]
use std::{
    io::Read,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    os::unix::net::UnixListener,
    thread,
    time::Duration,
};

#[cfg(any(target_os = "linux", test))]
use crate::egress_bridge::relay_streams;

#[cfg(any(target_os = "linux", test))]
/// Longest a connection may stay silent.
const IO_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(any(target_os = "linux", test))]
/// Answers the connections to `listener` until the process ends.
pub(crate) fn serve(listener: UnixListener) {
    thread::spawn(move || {
        for daemon in listener.incoming().flatten() {
            thread::spawn(move || drop(relay(daemon)));
        }
    });
}

#[cfg(any(target_os = "linux", test))]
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

/// Starts a connection to the socket with the `port` it is for, if any.
pub(crate) fn name_port(mut zone: UnixStream, port: Option<u16>) -> io::Result<UnixStream> {
    if let Some(port) = port {
        zone.write_all(&port.to_be_bytes())?;
    }
    Ok(zone)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::egress_bridge::{LOOPBACK_ANY_PORT, LoopbackNetBridge};

    #[test]
    fn a_connection_reaches_the_port_it_names() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("callback.sock");
        serve(crate::unix_socket::bind(&socket).unwrap());
        let program = TcpListener::bind(LOOPBACK_ANY_PORT).unwrap();
        let port = program.local_addr().unwrap().port();
        let answer = thread::spawn(move || {
            let (mut asked, _) = program.accept().unwrap();
            let mut text = [0; 4];
            asked.read_exact(&mut text).unwrap();
            asked.write_all(b"done").unwrap();
            text
        });

        // Here the zone's loopback is also the computer's, so the port that
        // the bridge takes can't be the program's.
        let named = UnixStream::connect(&socket).unwrap();
        let mut named = name_port(named, Some(port)).unwrap();
        named.write_all(b"code").unwrap();
        let mut text = String::new();
        named.read_to_string(&mut text).unwrap();
        assert_eq!(text, "done");
        assert_eq!(&answer.join().unwrap(), b"code");
    }

    #[test]
    fn a_port_in_use_is_an_error() {
        let taken = TcpListener::bind(LOOPBACK_ANY_PORT).unwrap();
        let port = taken.local_addr().unwrap().port();
        assert!(LoopbackNetBridge::to_zone_port(port, "/nowhere").is_err());
    }
}
