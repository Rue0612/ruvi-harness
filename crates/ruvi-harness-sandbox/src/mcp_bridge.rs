//! `mcp-bridge`: joins an agent's stdio MCP client to its MCP socket.
//!
//! ACP v1 requires agents to support only stdio MCP servers, so the daemon
//! hands agents `<trampoline> mcp-bridge` as their MCP server. The bridge
//! connects to the fixed in-zone socket ([`crate::ZONE_A_MCP_DIR`] /
//! [`crate::MCP_SOCKET_NAME`]), takes no arguments, and only copies
//! newline-delimited messages both ways, each at most
//! [`MAX_MCP_MESSAGE_BYTES`]. It ends when either side closes; a longer
//! message closes both sides.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;

/// First argument selecting the bridge mode of the trampoline binaries.
pub const MCP_BRIDGE_ARG: &str = "mcp-bridge";
/// Largest MCP message, newline excluded, carried in either direction.
pub const MAX_MCP_MESSAGE_BYTES: usize = 1024 * 1024;
/// Exit status after a clean close.
const EXIT_OK: i32 = 0;
/// Exit status when the socket cannot be reached or a message is refused.
const EXIT_FAILURE: i32 = 1;

/// Runs the bridge between this process's stdio and the in-zone MCP socket.
#[must_use]
pub fn run() -> i32 {
    let socket = Path::new(crate::ZONE_A_MCP_DIR).join(crate::MCP_SOCKET_NAME);
    let stream = match UnixStream::connect(&socket) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!("mcp-bridge: cannot connect to {}: {err}", socket.display());
            return EXIT_FAILURE;
        }
    };
    match bridge(stream, io::stdin(), io::stdout()) {
        Ok(()) => EXIT_OK,
        Err(err) => {
            eprintln!("mcp-bridge: {err}");
            EXIT_FAILURE
        }
    }
}

/// Copies `input` to `socket` on a helper thread and `socket` to `output` on
/// this one. Returns when the socket side ends: after the server closes, or
/// at once when either direction carries an oversized message. The end of
/// `input` half-closes the socket so the server can finish answering.
pub fn bridge<R, W>(socket: UnixStream, input: R, mut output: W) -> io::Result<()>
where
    R: Read + Send + 'static,
    W: Write,
{
    let mut to_socket = socket.try_clone()?;
    let closer = socket.try_clone()?;
    thread::spawn(move || {
        let how = match copy_messages(BufReader::new(input), &mut to_socket) {
            Ok(()) => Shutdown::Write,
            Err(_) => Shutdown::Both,
        };
        let _ = to_socket.shutdown(how);
    });
    let result = copy_messages(BufReader::new(socket), &mut output);
    let _ = closer.shutdown(Shutdown::Both);
    result
}

/// Forwards whole lines until EOF; refuses one over the bound without
/// forwarding any of it.
fn copy_messages(mut reader: impl BufRead, writer: &mut impl Write) -> io::Result<()> {
    // One extra byte for the newline, one more to notice an oversized line.
    let cap = u64::try_from(MAX_MCP_MESSAGE_BYTES).unwrap_or(u64::MAX) + 2;
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.by_ref().take(cap).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let body = line.strip_suffix(b"\n").unwrap_or(&line);
        if body.len() > MAX_MCP_MESSAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("message longer than {MAX_MCP_MESSAGE_BYTES} bytes"),
            ));
        }
        writer.write_all(&line)?;
        writer.flush()?;
    }
}

#[cfg(test)]
#[path = "mcp_bridge_tests.rs"]
mod tests;
