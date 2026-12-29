//! The connections of clients, which Ruvi's service opens and checks
//! (decision `0082`).
//!
//! Inside its sandbox the daemon can't tell who connects, so it doesn't
//! listen: Ruvi's service does that outside and passes each connection that
//! belongs to the user. The two speak one line of JSON at a time, on the
//! socket [`SERVICES_ENV`](ruvi_harness_sandbox::SERVICES_ENV) names. A line
//! and its connection always travel together, and anything else ends the
//! daemon.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::{self, IoSliceMut, Write};
use std::mem::MaybeUninit;
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;

use rustix::io::retry_on_intr;
use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SocketType,
    recvmsg, sockopt,
};
use ruvi_harness_sandbox::unix_socket;
use serde::Deserialize;
use serde_json::json;

use crate::lifetime::Lifetime;
use crate::log::say;

/// Asks for the connections of the clients, for as long as it stays open.
const TAKE: &str = "connections/take";
/// One of them, with its descriptor beside the line.
const CONNECTION: &str = "connection";
/// Says that an agent is at work, for as long as it stays open. Ruvi shows it
/// in its tray icon.
const WORK: &str = "service/work";
/// Longest line. They are short: this only bounds what is kept.
const MAX_LINE_BYTES: usize = 4096;

/// A line of Ruvi's service.
#[derive(Deserialize)]
struct Message {
    method: String,
}

/// The daemon's end of the socket of Ruvi's service.
#[derive(Clone, Debug)]
pub struct Services(Arc<UnixStream>);

impl Services {
    /// Connects to the socket at `path`, the value of [`SERVICES_ENV`](ruvi_harness_sandbox::SERVICES_ENV).
    ///
    /// # Errors
    /// When nobody listens there.
    pub fn connect(path: &OsStr) -> io::Result<Self> {
        unix_socket::connect(Path::new(path)).map(|stream| Self(Arc::new(stream)))
    }

    /// Asks for the connections. Only from then on clients are let in.
    ///
    /// # Errors
    /// When Ruvi's service is gone.
    pub fn take(&self) -> io::Result<Connections> {
        (&*self.0).write_all(format!("{}\n", json!({ "method": TAKE })).as_bytes())?;
        Ok(Connections {
            stream: Arc::clone(&self.0),
            text: Vec::new(),
            fds: VecDeque::new(),
        })
    }

    /// Asks for no more. What was passed before Ruvi's service hears it
    /// still arrives, and then the end.
    pub fn close(&self) {
        let _ = self.0.shutdown(Shutdown::Write);
    }
}

/// Keeps a `service/work` connection to the socket at `path` open while an
/// agent takes a turn. A Ruvi that doesn't know it closes it, and nothing
/// else changes.
pub fn tell_work(path: &Path, life: &Lifetime) {
    // One at once: from then on Ruvi can tell an idle agent from a service
    // that never says.
    drop(open_work(path));
    loop {
        life.wait_until_working(true);
        let open = open_work(path);
        life.wait_until_working(false);
        drop(open);
    }
}

fn open_work(path: &Path) -> Option<UnixStream> {
    let open = unix_socket::connect(path).and_then(|mut stream| {
        let line = format!("{}\n", json!({ "method": WORK, "params": {} }));
        stream.write_all(line.as_bytes()).map(|()| stream)
    });
    open.map_err(|err| say(&format!("cannot tell Ruvi about the work: {err}")))
        .ok()
}

/// The connections that Ruvi's service passes.
#[derive(Debug)]
pub struct Connections {
    stream: Arc<UnixStream>,
    /// Received and not used yet. An error stands for a descriptor that
    /// this process had no room for.
    text: Vec<u8>,
    fds: VecDeque<io::Result<OwnedFd>>,
}

impl Connections {
    /// Waits for the next one. `None` once Ruvi's service closed its end.
    ///
    /// # Errors
    /// When what arrives isn't one connection for each line. Nothing after
    /// that can be trusted to belong together.
    pub fn wait_for_next(&mut self) -> io::Result<Option<UnixStream>> {
        loop {
            while let Some(fd) = self.take_message()? {
                match fd.and_then(connected) {
                    Ok(stream) => return Ok(Some(stream)),
                    Err(err) => say(&format!("connection rejected: {err}")),
                }
            }
            if self.receive()? == 0 {
                let whole = self.text.is_empty() && self.fds.is_empty();
                return whole.then_some(None).ok_or_else(|| wrong("a cut line"));
            }
        }
    }

    /// The descriptor of the first whole line, if there is one.
    fn take_message(&mut self) -> io::Result<Option<io::Result<OwnedFd>>> {
        let Some(end) = self.text.iter().position(|byte| *byte == b'\n') else {
            if self.text.len() > MAX_LINE_BYTES {
                return Err(wrong("a line that is too long"));
            }
            return Ok(None);
        };
        let line: Vec<u8> = self.text.drain(..=end).collect();
        let message: Message = serde_json::from_slice(&line)?;
        if message.method != CONNECTION {
            return Err(wrong("an unknown message"));
        }
        let fd = self.fds.pop_front();
        let fd = fd.ok_or_else(|| wrong("a line without its connection"))?;
        if self.text.is_empty() && !self.fds.is_empty() {
            return Err(wrong("more than one connection for a line"));
        }
        Ok(Some(fd))
    }

    /// Waits for more and keeps it. How many bytes came: none at the end.
    fn receive(&mut self) -> io::Result<usize> {
        let mut text = [0; MAX_LINE_BYTES];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut beside = RecvAncillaryBuffer::new(&mut space);
        let received = retry_on_intr(|| {
            let mut parts = [IoSliceMut::new(&mut text)];
            let flags = RecvFlags::CMSG_CLOEXEC;
            recvmsg(&*self.stream, &mut parts, &mut beside, flags)
        })?;
        let before = self.fds.len();
        for message in beside.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = message {
                self.fds.extend(fds.map(Ok));
            }
        }
        if received.flags.contains(ReturnFlags::CTRUNC) {
            if self.fds.len() > before {
                return Err(wrong("too many descriptors"));
            }
            let full = io::Error::other("too many files are open");
            self.fds.push_back(Err(full));
        }
        self.text.extend_from_slice(&text[..received.bytes]);
        Ok(received.bytes)
    }
}

/// `fd` as the stream of a client, which waits when it reads.
fn connected(fd: OwnedFd) -> io::Result<UnixStream> {
    let is_ours = sockopt::socket_domain(&fd)? == AddressFamily::UNIX
        && sockopt::socket_type(&fd)? == SocketType::STREAM;
    if !is_ours {
        return Err(wrong("something that is no Unix stream"));
    }
    let stream = UnixStream::from(fd);
    // Refuses one that listens.
    stream.peer_addr()?;
    stream.set_nonblocking(false)?;
    Ok(stream)
}

fn wrong(what: &str) -> io::Error {
    let what = format!("Ruvi's service sent {what}");
    io::Error::new(io::ErrorKind::InvalidData, what)
}

#[cfg(test)]
#[path = "services_tests.rs"]
mod tests;
