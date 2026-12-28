//! Lets the daemon reach a program that listens on the loopback of its zone,
//! for a sign-in whose answer comes from the user's browser.
//!
//! The zone shares no network with the computer, so the relay leaves a
//! Unix socket. A connection to it starts with the port, in two bytes. Ruvi
//! takes the browser's request and gives the daemon its path and query, which
//! [`send_answer`] asks the program for, as the browser would.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

/// Longest a connection may stay silent.
pub(crate) const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// Most of a page for the browser that is read before it is dropped.
const MAX_ANSWER_BYTES: u64 = 1024 * 1024;

/// Asks the program at `port` of the zone that left `socket` for `target`, and
/// waits until it answered. What it says is for a browser, so it is dropped.
///
/// # Errors
/// When nobody listens there, or not for long enough.
pub fn send_answer(socket: &Path, port: u16, target: &str) -> io::Result<()> {
    let mut zone = crate::unix_socket::connect(socket)?;
    zone.set_read_timeout(Some(IO_TIMEOUT))?;
    zone.set_write_timeout(Some(IO_TIMEOUT))?;
    zone.write_all(&port.to_be_bytes())?;
    let host = format!("localhost:{port}");
    write!(
        zone,
        "GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )?;
    io::copy(&mut zone.take(MAX_ANSWER_BYTES), &mut io::sink()).map(drop)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;
    use crate::callback_zone::serve;
    use crate::egress_bridge::LOOPBACK_ANY_PORT;

    #[test]
    fn the_program_is_asked_as_by_the_browser() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("callback.sock");
        serve(crate::unix_socket::bind(&socket).unwrap());
        let program = TcpListener::bind(LOOPBACK_ANY_PORT).unwrap();
        let port = program.local_addr().unwrap().port();
        let asked = thread::spawn(move || {
            let (mut browser, _) = program.accept().unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                browser.read_exact(&mut byte).unwrap();
                head.extend(byte);
            }
            browser.write_all(b"HTTP/1.1 200 OK\r\n\r\ndone").unwrap();
            String::from_utf8(head).unwrap()
        });
        send_answer(&socket, port, "/callback?code=1").unwrap();
        assert_eq!(
            asked.join().unwrap(),
            format!(
                "GET /callback?code=1 HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n"
            )
        );
    }
}
