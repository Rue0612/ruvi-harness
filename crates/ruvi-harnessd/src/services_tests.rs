//! The connections that Ruvi's service passes, over a socket pair.

use std::io::{BufRead, BufReader, IoSlice, Read};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixListener;
use std::time::Duration;

use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};

use super::*;

/// Longest a read may take on a busy machine.
const LONGEST: Duration = Duration::from_secs(10);
const CONNECTION: &str = "{\"method\":\"connection\"}\n";

/// Ruvi's service and what the daemon took from it.
fn pair() -> (UnixStream, Connections) {
    let (service, _, connections) = with_services();
    (service, connections)
}

fn with_services() -> (UnixStream, Services, Connections) {
    let (service, daemon) = UnixStream::pair().unwrap();
    service.set_read_timeout(Some(LONGEST)).unwrap();
    let services = Services(Arc::new(daemon));
    let connections = services.take().unwrap();
    let mut asked = String::new();
    BufReader::new(&service).read_line(&mut asked).unwrap();
    assert_eq!(asked, "{\"method\":\"connections/take\"}\n");
    (service, services, connections)
}

/// Sends `text` with `fds` beside it, in one message.
fn send(service: &UnixStream, text: &str, fds: &[BorrowedFd<'_>]) {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(8))];
    let mut beside = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() {
        assert!(beside.push(SendAncillaryMessage::ScmRights(fds)));
    }
    let text = [IoSlice::new(text.as_bytes())];
    sendmsg(service, &text, &mut beside, SendFlags::empty()).unwrap();
}

/// The client's end of a connection that was passed.
fn pass(service: &UnixStream) -> UnixStream {
    let (client, passed) = UnixStream::pair().unwrap();
    send(service, CONNECTION, &[passed.as_fd()]);
    client
}

fn assert_joined(mut client: UnixStream, mut taken: UnixStream) {
    client.write_all(b"x").unwrap();
    let mut got = [0];
    taken.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"x");
}

#[test]
fn each_connection_arrives_in_its_order() {
    let (service, mut connections) = pair();
    let clients: Vec<_> = (0..3).map(|_| pass(&service)).collect();
    for client in clients {
        assert_joined(client, connections.wait_for_next().unwrap().unwrap());
    }
    drop(service);
    assert!(connections.wait_for_next().unwrap().is_none());
}

/// The programs the daemon starts must not get somebody's connection.
#[test]
fn a_connection_is_closed_in_the_programs_the_daemon_starts() {
    let (service, mut connections) = pair();
    let _client = pass(&service);
    let taken = connections.wait_for_next().unwrap().unwrap();
    let flags = rustix::io::fcntl_getfd(&taken).unwrap();
    assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
}

#[test]
fn a_connection_that_does_not_wait_waits_here() {
    let (service, mut connections) = pair();
    let (_client, passed) = UnixStream::pair().unwrap();
    passed.set_nonblocking(true).unwrap();
    send(&service, CONNECTION, &[passed.as_fd()]);
    let taken = connections.wait_for_next().unwrap().unwrap();
    let flags = rustix::fs::fcntl_getfl(&taken).unwrap();
    assert!(!flags.contains(rustix::fs::OFlags::NONBLOCK));
}

#[test]
fn a_line_in_two_parts_is_one() {
    let (service, mut connections) = pair();
    let (client, passed) = UnixStream::pair().unwrap();
    let (start, end) = CONNECTION.split_at(5);
    send(&service, start, &[passed.as_fd()]);
    send(&service, end, &[]);
    assert_joined(client, connections.wait_for_next().unwrap().unwrap());
}

#[test]
fn what_is_no_connection_is_dropped_and_the_next_one_arrives() {
    let (service, mut connections) = pair();
    let tmp = tempfile::tempdir().unwrap();
    let file = std::fs::File::create(tmp.path().join("file")).unwrap();
    let listener = UnixListener::bind(tmp.path().join("socket")).unwrap();
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let tcp = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let (datagram, _other) = std::os::unix::net::UnixDatagram::pair().unwrap();
    for wrong in [
        file.as_fd(),
        listener.as_fd(),
        tcp.as_fd(),
        datagram.as_fd(),
    ] {
        send(&service, CONNECTION, &[wrong]);
    }
    let client = pass(&service);
    assert_joined(client, connections.wait_for_next().unwrap().unwrap());
}

/// A mix-up could give one client's connection the place of another's.
#[test]
fn anything_but_one_connection_for_each_line_ends_it() {
    let (_client, passed) = UnixStream::pair().unwrap();
    let one = passed.as_fd();
    let other = "{\"method\":\"other\"}\n";
    let long = "x".repeat(MAX_LINE_BYTES + 1);
    let wrong: [(&str, &[BorrowedFd<'_>]); 7] = [
        (CONNECTION, &[]),
        (CONNECTION, &[one, one]),
        (CONNECTION, &[one, one, one, one, one]),
        (other, &[one]),
        ("no json\n", &[one]),
        (&long, &[one]),
        ("{\"method\":", &[one]),
    ];
    for (text, fds) in wrong {
        let (service, mut connections) = pair();
        send(&service, text, fds);
        drop(service);
        assert!(
            connections.wait_for_next().is_err(),
            "{text:.40} {}",
            fds.len()
        );
    }
}

#[test]
fn what_was_passed_before_the_end_still_arrives() {
    let (service, services, mut connections) = with_services();
    services.close();
    let mut left = Vec::new();
    (&service).read_to_end(&mut left).unwrap();
    assert!(left.is_empty(), "Ruvi's service hears the end");
    let client = pass(&service);
    drop(service);
    assert_joined(client, connections.wait_for_next().unwrap().unwrap());
    assert!(connections.wait_for_next().unwrap().is_none());
}
