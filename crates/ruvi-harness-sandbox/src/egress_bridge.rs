//! Loopback TCP -> Unix socket bridge (`LoopbackNetBridge`) and bidirectional
//! stream relay for Zone A agents.

#![cfg(unix)]

use std::io;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const BRIDGE_IO_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connection may carry nothing, either way, before it closes: a
/// model can think for minutes before it says a word. It is noticed after one
/// to two times this.
#[cfg(not(test))]
pub(crate) const MAX_QUIET: Duration = Duration::from_secs(5 * 60);
#[cfg(test)]
pub(crate) const MAX_QUIET: Duration = Duration::from_secs(2);
const RELAY_BUF_BYTES: usize = 16 * 1024;
/// Loopback address with a port chosen by the kernel.
pub(crate) const LOOPBACK_ANY_PORT: &str = "127.0.0.1:0";

/// Loopback forwarder run inside Zone A to bridge `127.0.0.1:<port>` (`HTTP_PROXY`)
/// onto the mounted per-agent `proxy.sock` without needing host networking.
#[derive(Debug)]
pub struct LoopbackNetBridge {
    local_addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl LoopbackNetBridge {
    /// Binds `127.0.0.1:0` and relays every connection to `proxy_socket`.
    pub fn start(proxy_socket: impl Into<PathBuf>) -> io::Result<Self> {
        Self::from_listener(TcpListener::bind(LOOPBACK_ANY_PORT)?, proxy_socket)
    }

    /// Relays every connection accepted on an already bound `listener` to
    /// `proxy_socket`. The relay binds before it applies Landlock
    /// (which then forbids binding) and starts the relay afterwards, so the
    /// relay threads run confined.
    pub fn from_listener(
        listener: TcpListener,
        proxy_socket: impl Into<PathBuf>,
    ) -> io::Result<Self> {
        let proxy_socket = proxy_socket.into();
        let local_addr = listener.local_addr()?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let accept_thread = thread::spawn(move || {
            for incoming in listener.incoming() {
                if thread_shutdown.load(Ordering::Acquire) {
                    break;
                }
                let Ok(tcp) = incoming else {
                    if thread_shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    continue;
                };
                if thread_shutdown.load(Ordering::Acquire) {
                    break;
                }
                let target = proxy_socket.clone();
                thread::spawn(move || {
                    if let Ok(unix) = crate::unix_socket::connect(&target) {
                        let _ = tcp.set_read_timeout(Some(MAX_QUIET));
                        let _ = tcp.set_write_timeout(Some(BRIDGE_IO_TIMEOUT));
                        let _ = unix.set_read_timeout(Some(MAX_QUIET));
                        let _ = unix.set_write_timeout(Some(BRIDGE_IO_TIMEOUT));
                        relay_streams(tcp, unix);
                    }
                });
            }
        });
        Ok(Self {
            local_addr,
            shutdown,
            accept_thread: Some(accept_thread),
        })
    }

    /// Loopback TCP address inside the agent namespace (`http://127.0.0.1:<port>`).
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Stops the loopback bridge accept loop.
    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.local_addr);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LoopbackNetBridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) trait RelayEndpoint: io::Read + io::Write + Send + Sized + 'static {
    fn clone_half(&self) -> io::Result<Self>;
    fn shutdown_write(&self) -> io::Result<()>;
}

impl RelayEndpoint for TcpStream {
    fn clone_half(&self) -> io::Result<Self> {
        self.try_clone()
    }

    fn shutdown_write(&self) -> io::Result<()> {
        self.shutdown(Shutdown::Write)
    }
}

impl RelayEndpoint for UnixStream {
    fn clone_half(&self) -> io::Result<Self> {
        self.try_clone()
    }

    fn shutdown_write(&self) -> io::Result<()> {
        self.shutdown(Shutdown::Write)
    }
}

/// Copies both ways until both sides are done sending. When nothing moves
/// either way for the read timeout of the streams, it ends.
pub(crate) fn relay_streams<A: RelayEndpoint, B: RelayEndpoint>(mut a_read: A, mut b_read: B) {
    let Ok(mut a_write) = a_read.clone_half() else {
        return;
    };
    let Ok(mut b_write) = b_read.clone_half() else {
        return;
    };
    let moved = Arc::new(AtomicU64::new(0));
    let also_moved = Arc::clone(&moved);
    let t1 = thread::spawn(move || {
        let _ = copy_while_alive(&mut a_read, &mut b_write, &moved);
        let _ = b_write.shutdown_write();
    });
    let t2 = thread::spawn(move || {
        let _ = copy_while_alive(&mut b_read, &mut a_write, &also_moved);
        let _ = a_write.shutdown_write();
    });
    let _ = t1.join();
    let _ = t2.join();
}

/// Copies one way. `moved` counts what goes either way, so that a side that
/// only listens to a long answer isn't taken for one that left.
fn copy_while_alive(
    from: &mut impl io::Read,
    to: &mut impl io::Write,
    moved: &AtomicU64,
) -> io::Result<()> {
    let mut buffer = [0; RELAY_BUF_BYTES];
    let mut seen = moved.load(Ordering::Acquire);
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => {
                to.write_all(&buffer[..read])?;
                moved.fetch_add(1, Ordering::AcqRel);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if is_timeout(&error) => {
                let now = moved.load(Ordering::Acquire);
                if now == seen {
                    return Err(error);
                }
                seen = now;
            }
            Err(error) => return Err(error),
        }
    }
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

#[cfg(test)]
#[path = "egress_bridge_tests.rs"]
mod tests;
