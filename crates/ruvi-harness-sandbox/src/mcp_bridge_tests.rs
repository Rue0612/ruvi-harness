use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::thread;

use super::{MAX_MCP_MESSAGE_BYTES, bridge};

/// The four ends of a bridge under test: what the agent writes to (its
/// stdin), what it reads from (its stdout), and the daemon's socket end.
struct Ends {
    agent_in: UnixStream,
    agent_out: UnixStream,
    server: UnixStream,
    bridge: thread::JoinHandle<std::io::Result<()>>,
}

fn start() -> Ends {
    let (agent_in, bridge_in) = UnixStream::pair().unwrap();
    let (agent_out, bridge_out) = UnixStream::pair().unwrap();
    let (bridge_sock, server) = UnixStream::pair().unwrap();
    let bridge = thread::spawn(move || bridge(bridge_sock, bridge_in, bridge_out));
    Ends {
        agent_in,
        agent_out,
        server,
        bridge,
    }
}

/// Verifies messages pass unchanged both ways and that the bridge ends
/// cleanly once the agent closes its stdin and the server then closes, which
/// is how an MCP session ends.
#[test]
fn copies_messages_both_ways_and_ends_when_both_close() {
    let mut ends = start();
    ends.agent_in.write_all(b"{\"id\":1}\n").unwrap();
    let mut server_reader = BufReader::new(ends.server.try_clone().unwrap());
    let mut line = String::new();
    server_reader.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"id\":1}\n");

    ends.server.write_all(b"{\"result\":2}\n").unwrap();
    let mut agent_reader = BufReader::new(ends.agent_out.try_clone().unwrap());
    line.clear();
    agent_reader.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"result\":2}\n");

    drop(ends.agent_in);
    line.clear();
    assert_eq!(
        server_reader.read_line(&mut line).unwrap(),
        0,
        "server sees EOF"
    );
    drop(server_reader);
    drop(ends.server);
    ends.bridge.join().unwrap().unwrap();
}

/// Verifies an agent message over the bound is not forwarded at all and
/// closes the connection, so the daemon never receives an oversized message
/// through the bridge.
#[test]
fn refuses_an_oversized_agent_message() {
    let mut ends = start();
    let mut big = vec![b'x'; MAX_MCP_MESSAGE_BYTES + 1];
    big.push(b'\n');
    let mut agent_in = ends.agent_in;
    let writer = thread::spawn(move || agent_in.write_all(&big));
    let mut received = Vec::new();
    ends.server.read_to_end(&mut received).unwrap();
    assert!(received.is_empty(), "nothing of the message is forwarded");
    writer.join().unwrap().unwrap();
    drop(ends.server);
    ends.bridge.join().unwrap().unwrap();
}

/// Verifies a message of exactly the bound still passes, so the limit is the
/// documented one and not one byte smaller.
#[test]
fn passes_a_message_of_exactly_the_bound() {
    let ends = start();
    let mut max = vec![b'x'; MAX_MCP_MESSAGE_BYTES];
    max.push(b'\n');
    let expected = max.len();
    let mut agent_in = ends.agent_in;
    let writer = thread::spawn(move || agent_in.write_all(&max));
    let mut line = Vec::new();
    BufReader::new(&ends.server)
        .read_until(b'\n', &mut line)
        .unwrap();
    assert_eq!(line.len(), expected);
    writer.join().unwrap().unwrap();
    // Dropping closes the socket. An explicit `shutdown` fails with ENOTCONN on
    // macOS once the bridge has already closed its end of the pair.
    drop(ends.server);
    ends.bridge.join().unwrap().unwrap();
}

/// Verifies an oversized server message is refused with an error and none of
/// it reaches the agent, so the bound holds in both directions.
#[test]
fn refuses_an_oversized_server_message() {
    let mut ends = start();
    let mut big = vec![b'y'; MAX_MCP_MESSAGE_BYTES + 1];
    big.push(b'\n');
    let mut server = ends.server;
    let writer = thread::spawn(move || {
        let _ = server.write_all(&big);
        server
    });
    let err = ends.bridge.join().unwrap().unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    drop(writer.join().unwrap());
    drop(ends.agent_in);
    let mut received = Vec::new();
    ends.agent_out.read_to_end(&mut received).unwrap();
    assert!(
        received.is_empty(),
        "nothing of the message reaches the agent"
    );
}
