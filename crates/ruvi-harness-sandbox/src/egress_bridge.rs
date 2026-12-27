//! Loopback TCP -> Unix socket bridge (`LoopbackNetBridge`) and bidirectional
//! stream relay for Zone A agents.

#![cfg(unix)]

use std::io;
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const BRIDGE_IO_TIMEOUT: Duration = Duration::from_secs(30);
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
    /// `proxy_socket`. The Zone A trampoline binds before it applies Landlock
    /// (which then forbids binding) and starts the relay afterwards, so the
    /// relay threads run confined.
    pub fn from_listener(
        listener: TcpListener,
        proxy_socket: impl Into<PathBuf>,
    ) -> io::Result<Self> {
        Self::relay(listener, proxy_socket.into(), None)
    }

    /// Relays `127.0.0.1:port` of this computer to the same port inside the
    /// zone that left its callback `socket`.
    pub fn to_zone_port(port: u16, socket: impl Into<PathBuf>) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        Self::relay(listener, socket.into(), Some(port))
    }

    fn relay(
        listener: TcpListener,
        proxy_socket: PathBuf,
        zone_port: Option<u16>,
    ) -> io::Result<Self> {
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
                    let unix = crate::unix_socket::connect(&target);
                    let unix = unix.and_then(|unix| crate::callback::name_port(unix, zone_port));
                    if let Ok(unix) = unix {
                        let _ = tcp.set_read_timeout(Some(BRIDGE_IO_TIMEOUT));
                        let _ = tcp.set_write_timeout(Some(BRIDGE_IO_TIMEOUT));
                        let _ = unix.set_read_timeout(Some(BRIDGE_IO_TIMEOUT));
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

pub(crate) fn relay_streams<A: RelayEndpoint, B: RelayEndpoint>(mut a_read: A, mut b_read: B) {
    let Ok(mut a_write) = a_read.clone_half() else {
        return;
    };
    let Ok(mut b_write) = b_read.clone_half() else {
        return;
    };
    let t1 = thread::spawn(move || {
        let _ = io::copy(&mut a_read, &mut b_write);
        let _ = b_write.shutdown_write();
    });
    let t2 = thread::spawn(move || {
        let _ = io::copy(&mut b_read, &mut a_write);
        let _ = a_write.shutdown_write();
    });
    let _ = t1.join();
    let _ = t2.join();
}
