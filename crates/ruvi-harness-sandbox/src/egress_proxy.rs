//! Egress Allowlist Proxy and Zone A `LoopbackNetBridge` (Ruvi ADR 0015).
//!
//! Zone A agents run without `--share-net` and only receive a single Unix
//! domain socket (`proxy.sock`) inside a private `0700` directory. Outbound
//! requests are parsed strictly once ([`EgressHost`]), scanned for canary tokens
//! and leaked secrets (tripping an immediate kill-switch), checked against the
//! domain/port allowlist and enriched with API keys only on the Zone B proxy
//! side. They go out through Ruvi's site filter (decision `0087`), which looks
//! up the names and refuses private addresses.
//!
//! The scan covers forward requests in full. Of a `CONNECT` tunnel it covers the
//! request head and the bytes that came with it: the rest is TLS between the
//! agent and the host, relayed unread. Agents with a login of their own reach
//! their provider this way.

use std::sync::Arc;

use crate::canary::ScanVerdict;
#[cfg(unix)]
pub use crate::egress_bridge::LoopbackNetBridge;
#[cfg(unix)]
use crate::egress_bridge::MAX_QUIET;
pub use crate::egress_policy::EgressPolicy;
pub use crate::egress_proxy_parse::{
    DEFAULT_HTTP_PORT, DEFAULT_HTTPS_PORT, MAX_PROXY_HEADER_BYTES, ProxyParseError,
};
#[cfg(unix)]
use crate::egress_way::{FilterWay, Unreached};
#[cfg(unix)]
use crate::zones::EgressHost;

/// Default filename for a Zone A agent's egress proxy socket.
pub const DEFAULT_PROXY_SOCKET_NAME: &str = "proxy.sock";
/// Maximum concurrent client connections accepted by [`EgressProxyServer`].
pub const MAX_PROXY_CONNECTIONS: usize = 32;
/// Maximum response bytes relayed from an upstream HTTP/TLS forward response
/// (64 MiB), bounding memory/bandwidth abuse while permitting large streams.
pub const MAX_UPSTREAM_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;
#[cfg(unix)]
const PROXY_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(unix)]
const KILLED_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);
#[cfg(unix)]
const KILLED_DRAIN_BUF_BYTES: usize = 4096;
/// Maximum buffered client bytes drained before writing an early error reply.
#[cfg(unix)]
const MAX_ERROR_DRAIN_BYTES: usize = 64 * 1024;
/// What an agent reads for a site that is in its list and not in Ruvi's.
#[cfg(unix)]
const CLOSED_SITE: &str = "Ruvi doesn't open this site: `sites` of config.toml doesn't list it now";
/// What an agent reads when it, or all agents together, have too many
/// connections open.
#[cfg(unix)]
const BUSY: &str = "too many connections are open: try again in a moment";
#[cfg(unix)]
const SOCKET_FILE_MODE: u32 = 0o600;

/// Callback invoked synchronously when the egress scanner triggers on a leak.
pub type KillSwitchCallback = Arc<dyn Fn(&ScanVerdict) + Send + Sync>;

/// RAII guard tracking an active proxy worker thread.
#[cfg(unix)]
struct ActiveConnGuard(Arc<std::sync::atomic::AtomicUsize>);

#[cfg(unix)]
impl ActiveConnGuard {
    fn try_acquire(counter: &Arc<std::sync::atomic::AtomicUsize>) -> Option<Self> {
        use std::sync::atomic::Ordering;
        let mut current = counter.load(Ordering::Acquire);
        loop {
            if current >= MAX_PROXY_CONNECTIONS {
                return None;
            }
            match counter.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self(Arc::clone(counter))),
                Err(observed) => current = observed,
            }
        }
    }
}

#[cfg(unix)]
impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::Release);
    }
}

/// Zone B Unix-socket HTTP/CONNECT allowlist proxy with secret/canary kill-switch.
#[cfg(unix)]
pub struct EgressProxyServer {
    socket_path: std::path::PathBuf,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    killed: Arc<std::sync::atomic::AtomicBool>,
    accept_thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(unix)]
impl std::fmt::Debug for EgressProxyServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EgressProxyServer")
            .field("socket_path", &self.socket_path)
            .field("killed", &self.is_killed())
            .finish_non_exhaustive()
    }
}

#[cfg(unix)]
impl EgressProxyServer {
    /// Hardens the socket parent dir to `0700`, binds `socket_path` (`0600`),
    /// and starts serving requests until [`Self::shutdown`] or `Drop`.
    ///
    /// The kernel lets only this user connect to such a socket. `SO_PEERCRED`
    /// can't say more: in its own sandbox the daemon has no process number for
    /// a program of another one (harness ADR `0086`).
    pub fn start(
        socket_path: impl Into<std::path::PathBuf>,
        policy: EgressPolicy,
        registry: Arc<crate::canary::CanaryRegistry>,
        on_kill_switch: Option<KillSwitchCallback>,
    ) -> std::io::Result<Self> {
        let socket_path = socket_path.into();
        let parent = socket_path.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "socket has no parent")
        })?;
        crate::unix_socket::check_path(&socket_path)?;
        crate::private_fs::ensure_private_dir(parent)?;
        crate::unix_socket::cleanup_stale_socket(&socket_path).map_err(|err| match err {
            crate::unix_socket::StaleSocketError::NotASocket => std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "refusing to replace non-socket path",
            ),
            crate::unix_socket::StaleSocketError::AlreadyInUse => std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "proxy socket is already active",
            ),
            crate::unix_socket::StaleSocketError::Io(io_err) => io_err,
        })?;
        let listener = crate::unix_socket::bind(&socket_path)?;
        std::fs::set_permissions(
            &socket_path,
            std::os::unix::fs::PermissionsExt::from_mode(SOCKET_FILE_MODE),
        )?;

        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let active_conns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let tls = crate::egress_tls::TlsOriginator::for_policy(&policy)?;
        let ctx = Arc::new(ServerContext {
            tls,
            way: FilterWay::from_env(),
            policy,
            registry,
            on_kill_switch,
            killed: Arc::clone(&killed),
        });
        let thread_shutdown = Arc::clone(&shutdown);
        let accept_thread = std::thread::spawn(move || {
            accept_loop(&listener, &thread_shutdown, &active_conns, &ctx);
        });
        Ok(Self {
            socket_path,
            shutdown,
            killed,
            accept_thread: Some(accept_thread),
        })
    }

    /// Filesystem path of the bound Unix socket.
    #[must_use]
    pub fn socket_path(&self) -> &std::path::Path {
        &self.socket_path
    }

    /// `true` once a canary token or registered secret tripped the permanent
    /// proxy kill-switch.
    #[must_use]
    pub fn is_killed(&self) -> bool {
        self.killed.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Stops accepting new connections and removes the Unix socket file.
    pub fn shutdown(&mut self) {
        self.shutdown
            .store(true, std::sync::atomic::Ordering::Release);
        let _ = crate::unix_socket::connect(&self.socket_path);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

#[cfg(unix)]
fn accept_loop(
    listener: &std::os::unix::net::UnixListener,
    shutdown: &std::sync::atomic::AtomicBool,
    active_conns: &Arc<std::sync::atomic::AtomicUsize>,
    ctx: &Arc<ServerContext>,
) {
    use std::sync::atomic::Ordering;

    for incoming in listener.incoming() {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        let Ok(mut stream) = incoming else {
            if shutdown.load(Ordering::Acquire) {
                break;
            }
            continue;
        };
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        let Some(conn_guard) = ActiveConnGuard::try_acquire(active_conns) else {
            let _ = stream.set_write_timeout(Some(KILLED_DRAIN_TIMEOUT));
            reply_error_and_close(&mut stream, 503, "Service Unavailable", BUSY);
            continue;
        };
        let worker_ctx = Arc::clone(ctx);
        std::thread::spawn(move || {
            let _guard = conn_guard;
            handle_client(stream, &worker_ctx);
        });
    }
}

#[cfg(unix)]
impl Drop for EgressProxyServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(unix)]
struct ServerContext {
    tls: crate::egress_tls::TlsOriginator,
    way: FilterWay,
    policy: EgressPolicy,
    registry: Arc<crate::canary::CanaryRegistry>,
    on_kill_switch: Option<KillSwitchCallback>,
    killed: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(unix)]
fn handle_client(mut client: std::os::unix::net::UnixStream, ctx: &ServerContext) {
    use std::sync::atomic::Ordering;

    use crate::egress_proxy_parse::{ProxyParseError, read_proxy_request};

    let _ = client.set_read_timeout(Some(PROXY_IO_TIMEOUT));
    let _ = client.set_write_timeout(Some(PROXY_IO_TIMEOUT));

    if ctx.killed.load(Ordering::Acquire) {
        let _ = client.set_read_timeout(Some(KILLED_DRAIN_TIMEOUT));
        let mut discard = [0u8; KILLED_DRAIN_BUF_BYTES];
        let _ = std::io::Read::read(&mut client, &mut discard);
        reply_error_and_close(&mut client, 403, "Forbidden", "proxy killed");
        return;
    }

    let request = match read_proxy_request(&mut client) {
        Ok(req) => req,
        Err(err) => {
            let (code, reason) = match err {
                ProxyParseError::InvalidHost(_)
                | ProxyParseError::NullByte
                | ProxyParseError::HostHeaderMismatch => (403, "Forbidden"),
                _ => (400, "Bad Request"),
            };
            reply_error_and_close(&mut client, code, reason, &err.to_string());
            return;
        }
    };

    let scanner = crate::canary::SecretScanner::new(&ctx.registry);
    if check_and_trip_kill_switch(&request, &scanner, ctx) {
        reply_error_and_close(&mut client, 403, "Forbidden", "secret/canary leak blocked");
        return;
    }

    let route = match crate::egress_tls::route_request(&ctx.policy, &request.kind, &scanner) {
        Ok(route) => route,
        Err(crate::egress_tls::RouteError::SecretLeak(verdict)) => {
            trip_kill_switch(&verdict, ctx);
            reply_error_and_close(&mut client, 403, "Forbidden", "secret/canary leak blocked");
            return;
        }
        Err(crate::egress_tls::RouteError::Denied(reason)) => {
            reply_error_and_close(&mut client, 403, "Forbidden", reason);
            return;
        }
    };

    let upstream = match reach(ctx, route.host, route.port) {
        Ok(upstream) => upstream,
        Err(Unreached::Closed) => {
            reply_error_and_close(&mut client, 403, "Forbidden", CLOSED_SITE);
            return;
        }
        Err(Unreached::Busy) => {
            reply_error_and_close(&mut client, 503, "Service Unavailable", BUSY);
            return;
        }
        Err(Unreached::Down) => {
            reply_error_and_close(&mut client, 502, "Bad Gateway", "upstream connect failed");
            return;
        }
    };
    let _ = upstream.set_read_timeout(Some(PROXY_IO_TIMEOUT));
    let _ = upstream.set_write_timeout(Some(PROXY_IO_TIMEOUT));
    if route.tls {
        crate::egress_tls::relay_over_tls(client, upstream, &ctx.tls, &ctx.policy, &request.kind);
    } else {
        dispatch_to_upstream(client, upstream, request.kind);
    }
}

#[cfg(unix)]
fn check_and_trip_kill_switch(
    request: &crate::egress_proxy_parse::ParsedProxyRequest,
    scanner: &crate::canary::SecretScanner<'_>,
    ctx: &ServerContext,
) -> bool {
    use crate::egress_proxy_parse::ProxyRequestKind;

    let head_verdict = scanner.scan_bytes(&request.raw_head);
    let verdict = if head_verdict == ScanVerdict::Clean {
        match &request.kind {
            ProxyRequestKind::Forward { body, .. } => scanner.scan_bytes(body),
            ProxyRequestKind::Connect { initial_bytes, .. } => scanner.scan_bytes(initial_bytes),
        }
    } else {
        head_verdict
    };
    if verdict == ScanVerdict::Clean {
        return false;
    }
    trip_kill_switch(&verdict, ctx);
    true
}

#[cfg(unix)]
fn trip_kill_switch(verdict: &ScanVerdict, ctx: &ServerContext) {
    use std::sync::atomic::Ordering;

    if matches!(
        verdict,
        ScanVerdict::CanaryTriggered { .. } | ScanVerdict::RegisteredSecret
    ) {
        ctx.killed.store(true, Ordering::Release);
    }
    if let Some(cb) = &ctx.on_kill_switch {
        cb(verdict);
    }
}

#[cfg(unix)]
fn dispatch_to_upstream(
    mut client: std::os::unix::net::UnixStream,
    mut upstream: std::net::TcpStream,
    kind: crate::egress_proxy_parse::ProxyRequestKind,
) {
    use std::io::{Read, Write};

    use crate::egress_proxy_parse::ProxyRequestKind;

    match kind {
        ProxyRequestKind::Connect { initial_bytes, .. } => {
            if client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .is_err()
                || client.flush().is_err()
            {
                return;
            }
            if !initial_bytes.is_empty() && upstream.write_all(&initial_bytes).is_err() {
                return;
            }
            let _ = client.set_read_timeout(Some(MAX_QUIET));
            let _ = upstream.set_read_timeout(Some(MAX_QUIET));
            crate::egress_bridge::relay_streams(client, upstream);
        }
        forward @ ProxyRequestKind::Forward { .. } => {
            if crate::egress_forward::forward_http(&mut upstream, &forward, &[]).is_err() {
                reply_error_and_close(&mut client, 502, "Bad Gateway", "upstream write failed");
                return;
            }
            let _ = upstream.set_read_timeout(Some(MAX_QUIET));
            let _ = std::io::copy(&mut upstream.take(MAX_UPSTREAM_RESPONSE_BYTES), &mut client);
        }
    }
}

/// A connection to `host`. Ruvi opens only port 443.
#[cfg(unix)]
fn reach(
    ctx: &ServerContext,
    host: &EgressHost,
    port: u16,
) -> Result<std::net::TcpStream, Unreached> {
    #[cfg(test)]
    if let Some(addr) = ctx.policy.test_upstream_override {
        return std::net::TcpStream::connect(addr).map_err(|_| Unreached::Down);
    }
    if port != DEFAULT_HTTPS_PORT {
        return Err(Unreached::Closed);
    }
    ctx.way.reach(host)
}

#[cfg(unix)]
pub(crate) fn reply_error_and_close(
    stream: &mut std::os::unix::net::UnixStream,
    code: u16,
    reason: &str,
    body: &str,
) {
    use std::io::{Read, Write};

    // Drain a bounded slice of already-buffered client bytes before closing so
    // Linux AF_UNIX sends clean EOF instead of ECONNRESET on early rejection
    // without allowing a hostile client to spin the worker thread forever.
    if stream.set_nonblocking(true).is_ok() {
        let mut discard = [0u8; KILLED_DRAIN_BUF_BYTES];
        let mut drained = 0usize;
        while drained < MAX_ERROR_DRAIN_BYTES {
            match stream.read(&mut discard) {
                Ok(0) | Err(_) => break,
                Ok(n) => drained = drained.saturating_add(n),
            }
        }
        let _ = stream.set_nonblocking(false);
    }
    let response = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Write);
}

#[cfg(all(test, unix))]
#[path = "egress_proxy_tests.rs"]
mod tests;
