//! The only way of the harness to a site: Ruvi's site filter, which
//! `HTTPS_PROXY` names (decision `0087`). It holds the user's list from
//! outside this sandbox, looks the names up and refuses private addresses.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use crate::egress_proxy_parse::DEFAULT_HTTPS_PORT;
use crate::zones::EgressHost;

/// Where Ruvi names its filter. It sets it only for a service with sites.
const FILTER_ENV: &str = "HTTPS_PROXY";
const FILTER_SCHEME: &str = "http://";
/// How long the filter may take to answer: it tries a site for 30 s.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(40);
/// Longest head of its answer.
const MAX_ANSWER_BYTES: usize = 1024;
const HEAD_END: &[u8] = b"\r\n\r\n";

/// Why a site isn't reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unreached {
    /// Ruvi doesn't open it.
    Closed,
    /// Ruvi has too many connections open now.
    Busy,
    /// It doesn't answer, or Ruvi doesn't.
    Down,
}

/// Ruvi's filter, when this service has any site.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FilterWay(Option<SocketAddr>);

impl FilterWay {
    /// The one Ruvi named.
    pub(crate) fn from_env() -> Self {
        let named = std::env::var(FILTER_ENV).ok();
        Self(named.as_deref().and_then(filter_address))
    }

    /// A connection to port 443 of `host`.
    pub(crate) fn reach(self, host: &EgressHost) -> Result<TcpStream, Unreached> {
        let filter = self.0.ok_or(Unreached::Closed)?;
        let down = |_: io::Error| Unreached::Down;
        let stream = TcpStream::connect_timeout(&filter, ANSWER_TIMEOUT).map_err(down)?;
        match ask(&stream, host).map_err(down)?.as_str() {
            "200" => Ok(stream),
            "403" => Err(Unreached::Closed),
            "503" => Err(Unreached::Busy),
            _ => Err(Unreached::Down),
        }
    }
}

/// The address in `http://<address>`, when it is of this computer.
fn filter_address(named: &str) -> Option<SocketAddr> {
    let address = named.strip_prefix(FILTER_SCHEME)?.trim_end_matches('/');
    let address: SocketAddr = address.parse().ok()?;
    address.ip().is_loopback().then_some(address)
}

/// Asks for `host` and returns the status of the answer. Nothing after its
/// head is read: that is the site's.
fn ask(mut stream: &TcpStream, host: &EgressHost) -> io::Result<String> {
    stream.set_read_timeout(Some(ANSWER_TIMEOUT))?;
    stream.set_write_timeout(Some(ANSWER_TIMEOUT))?;
    let site = format!("{}:{DEFAULT_HTTPS_PORT}", host.as_str());
    write!(stream, "CONNECT {site} HTTP/1.1\r\nHost: {site}\r\n\r\n")?;
    let mut head = Vec::new();
    while !head.ends_with(HEAD_END) {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        head.extend(byte);
        if head.len() > MAX_ANSWER_BYTES {
            return Err(ErrorKind::InvalidData.into());
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut words = head.split(' ');
    match (words.next(), words.next()) {
        (Some(version), Some(status)) if version.starts_with("HTTP/1.") => Ok(status.to_owned()),
        _ => Err(ErrorKind::InvalidData.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// A filter that gives `answer`, and what it was asked.
    fn asked(answer: &'static str) -> (Result<TcpStream, Unreached>, String) {
        let filter = TcpListener::bind("127.0.0.1:0").unwrap();
        let way = FilterWay(Some(filter.local_addr().unwrap()));
        let served = thread::spawn(move || {
            let (mut stream, _) = filter.accept().unwrap();
            let mut head = Vec::new();
            while !head.ends_with(HEAD_END) {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                head.extend(byte);
            }
            let _ = stream.write_all(answer.as_bytes());
            String::from_utf8(head).unwrap()
        });
        let reached = way.reach(&EgressHost::parse("api.example.com").unwrap());
        (reached, served.join().unwrap())
    }

    #[test]
    fn a_listed_site_is_reached_and_none_of_its_bytes_is_lost() {
        let (reached, asked) = asked("HTTP/1.1 200 Connection Established\r\n\r\nfirst");
        assert_eq!(
            asked,
            "CONNECT api.example.com:443 HTTP/1.1\r\nHost: api.example.com:443\r\n\r\n"
        );
        let mut first = String::new();
        reached.unwrap().read_to_string(&mut first).unwrap();
        assert_eq!(first, "first");
    }

    #[test]
    fn anything_but_a_yes_reaches_nothing() {
        for (answer, why) in [
            ("HTTP/1.1 403 Forbidden\r\n\r\n", Unreached::Closed),
            ("HTTP/1.1 503 Service Unavailable\r\n\r\n", Unreached::Busy),
            ("HTTP/1.1 502 Bad Gateway\r\n\r\n", Unreached::Down),
            ("HTTP/1.1 2000 OK\r\n\r\n", Unreached::Down),
            ("200 200 OK\r\n\r\n", Unreached::Down),
            ("HTTP/1.1 200 OK\r\n", Unreached::Down),
            ("", Unreached::Down),
        ] {
            assert_eq!(asked(answer).0.unwrap_err(), why, "{answer:?}");
        }
        let host = EgressHost::parse("api.example.com").unwrap();
        assert_eq!(FilterWay(None).reach(&host).unwrap_err(), Unreached::Closed);
    }

    /// Why: a proxy elsewhere would see where the agents go.
    #[test]
    fn only_an_address_of_this_computer_is_the_filter() {
        let own = Some("127.0.0.1:4000".parse().unwrap());
        assert_eq!(filter_address("http://127.0.0.1:4000"), own);
        for other in [
            "http://192.0.2.1:4000",
            "http://proxy.example.com:4000",
            "https://127.0.0.1:4000",
            "127.0.0.1:4000",
            "",
        ] {
            assert_eq!(filter_address(other), None, "{other}");
        }
    }
}
