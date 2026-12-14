//! Egress Allowlist Proxy and Zone A `LoopbackNetBridge` (Ruvi ADR 0015).
//!
//! Zone A agents run without `--share-net` and only receive a single Unix
//! domain socket (`proxy.sock`) inside a private `0700` directory. Outbound
//! requests are parsed strictly once ([`EgressHost`]), scanned for canary tokens
//! and leaked secrets (tripping an immediate kill-switch), checked against the
//! domain/port allowlist, verified to resolve solely to public routable IPs,
//! and enriched with API keys only on the Zone B proxy side.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::Arc;

use crate::canary::ScanVerdict;
#[cfg(unix)]
pub use crate::egress_bridge::LoopbackNetBridge;
pub use crate::egress_proxy_parse::{
    DEFAULT_HTTP_PORT, DEFAULT_HTTPS_PORT, MAX_PROXY_HEADER_BYTES, ProxyParseError,
    is_public_routable_ip,
};
use crate::zones::EgressHost;

/// Default filename for a Zone A agent's egress proxy socket.
pub const DEFAULT_PROXY_SOCKET_NAME: &str = "proxy.sock";
#[cfg(unix)]
const PROXY_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(unix)]
const KILLED_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);
#[cfg(unix)]
const KILLED_DRAIN_BUF_BYTES: usize = 4096;
#[cfg(unix)]
const SOCKET_DIR_MODE: u32 = 0o700;
#[cfg(unix)]
const SOCKET_FILE_MODE: u32 = 0o600;

/// Callback invoked synchronously when the egress scanner triggers on a leak.
pub type KillSwitchCallback = Arc<dyn Fn(&ScanVerdict) + Send + Sync>;

/// Allowlist policy enforced by [`EgressProxyServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressPolicy {
    /// Strict ASCII domains permitted for outbound connections.
    pub allowed_hosts: BTreeSet<EgressHost>,
    /// Permitted destination TCP ports (defaults to `[443]`).
    pub allowed_ports: BTreeSet<u16>,
    /// Proxy-side headers (such as API keys) injected per allowlisted host on
    /// HTTP forward requests so agents never hold raw credentials.
    pub injected_headers: BTreeMap<EgressHost, Vec<(String, String)>>,
    #[cfg(test)]
    pub(crate) test_upstream_override: Option<SocketAddr>,
}

impl EgressPolicy {
    /// Creates an allowlist permitting `hosts` on port `443` only.
    #[must_use]
    pub fn new(hosts: impl IntoIterator<Item = EgressHost>) -> Self {
        let mut allowed_ports = BTreeSet::new();
        allowed_ports.insert(DEFAULT_HTTPS_PORT);
        Self {
            allowed_hosts: hosts.into_iter().collect(),
            allowed_ports,
            injected_headers: BTreeMap::new(),
            #[cfg(test)]
            test_upstream_override: None,
        }
    }

    /// Replaces the allowed destination port set.
    #[must_use]
    pub fn with_ports(mut self, ports: impl IntoIterator<Item = u16>) -> Self {
        self.allowed_ports = ports.into_iter().collect();
        self
    }

    /// Registers a header injected by the proxy when forwarding to `host`.
    pub fn inject_header(
        &mut self,
        host: EgressHost,
        name: impl Into<String>,
        value: impl Into<String>,
    ) {
        self.injected_headers
            .entry(host)
            .or_default()
            .push((name.into(), value.into()));
    }

    /// Returns `true` iff both `host` and `port` are explicitly allowlisted.
    #[must_use]
    pub fn is_allowed(&self, host: &EgressHost, port: u16) -> bool {
        self.allowed_hosts.contains(host) && self.allowed_ports.contains(&port)
    }

    #[cfg(test)]
    pub(crate) fn with_test_upstream(mut self, addr: SocketAddr) -> Self {
        self.test_upstream_override = Some(addr);
        self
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
        ensure_private_dir(parent)?;
        cleanup_stale_socket(&socket_path)?;
        let listener = std::os::unix::net::UnixListener::bind(&socket_path)?;
        std::fs::set_permissions(
            &socket_path,
            std::os::unix::fs::PermissionsExt::from_mode(SOCKET_FILE_MODE),
        )?;

        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ctx = Arc::new(ServerContext {
            policy,
            registry,
            on_kill_switch,
            killed: Arc::clone(&killed),
        });
        let thread_shutdown = Arc::clone(&shutdown);
        let accept_thread = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if thread_shutdown.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = incoming else {
                    if thread_shutdown.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    continue;
                };
                if thread_shutdown.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let worker_ctx = Arc::clone(&ctx);
                std::thread::spawn(move || handle_client(stream, &worker_ctx));
            }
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

    /// `true` once a canary token tripped the permanent proxy kill-switch.
    #[must_use]
    pub fn is_killed(&self) -> bool {
        self.killed.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Stops accepting new connections and removes the Unix socket file.
    pub fn shutdown(&mut self) {
        self.shutdown
            .store(true, std::sync::atomic::Ordering::Release);
        let _ = std::os::unix::net::UnixStream::connect(&self.socket_path);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.socket_path);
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
    policy: EgressPolicy,
    registry: Arc<crate::canary::CanaryRegistry>,
    on_kill_switch: Option<KillSwitchCallback>,
    killed: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(unix)]
fn handle_client(mut client: std::os::unix::net::UnixStream, ctx: &ServerContext) {
    use std::sync::atomic::Ordering;

    use crate::egress_proxy_parse::{ProxyParseError, ProxyRequestKind, read_proxy_request};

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

    if check_and_trip_kill_switch(&request, ctx) {
        reply_error_and_close(&mut client, 403, "Forbidden", "secret/canary leak blocked");
        return;
    }

    let (host, port) = match &request.kind {
        ProxyRequestKind::Connect { host, port, .. }
        | ProxyRequestKind::Forward { host, port, .. } => (host, *port),
    };
    if !ctx.policy.is_allowed(host, port) {
        reply_error_and_close(&mut client, 403, "Forbidden", "egress host/port denied");
        return;
    }

    let Some(upstream_addr) = resolve_public_upstream(&ctx.policy, host, port) else {
        reply_error_and_close(
            &mut client,
            403,
            "Forbidden",
            "upstream resolved to non-public or unresolvable address",
        );
        return;
    };

    let Ok(upstream) = std::net::TcpStream::connect_timeout(&upstream_addr, PROXY_IO_TIMEOUT)
    else {
        reply_error_and_close(&mut client, 502, "Bad Gateway", "upstream connect failed");
        return;
    };
    let _ = upstream.set_read_timeout(Some(PROXY_IO_TIMEOUT));
    let _ = upstream.set_write_timeout(Some(PROXY_IO_TIMEOUT));
    dispatch_to_upstream(client, upstream, &ctx.policy, request.kind);
}

#[cfg(unix)]
fn check_and_trip_kill_switch(
    request: &crate::egress_proxy_parse::ParsedProxyRequest,
    ctx: &ServerContext,
) -> bool {
    use std::sync::atomic::Ordering;

    use crate::canary::SecretScanner;
    use crate::egress_proxy_parse::ProxyRequestKind;

    let scanner = SecretScanner::new(&ctx.registry);
    let head_verdict = scanner.scan_bytes(&request.raw_head);
    let body_verdict = match &request.kind {
        ProxyRequestKind::Forward { body, .. } => scanner.scan_bytes(body),
        ProxyRequestKind::Connect { initial_bytes, .. } => scanner.scan_bytes(initial_bytes),
    };
    let verdict = if head_verdict == ScanVerdict::Clean {
        body_verdict
    } else {
        head_verdict
    };
    if verdict == ScanVerdict::Clean {
        return false;
    }
    if matches!(verdict, ScanVerdict::CanaryTriggered { .. }) {
        ctx.killed.store(true, Ordering::Release);
    }
    if let Some(cb) = &ctx.on_kill_switch {
        cb(&verdict);
    }
    true
}

#[cfg(unix)]
fn dispatch_to_upstream(
    mut client: std::os::unix::net::UnixStream,
    mut upstream: std::net::TcpStream,
    policy: &EgressPolicy,
    kind: crate::egress_proxy_parse::ProxyRequestKind,
) {
    use std::io::Write;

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
            crate::egress_bridge::relay_streams(client, upstream);
        }
        forward @ ProxyRequestKind::Forward { .. } => {
            if forward_http(&mut upstream, policy, &forward).is_err() {
                reply_error_and_close(&mut client, 502, "Bad Gateway", "upstream write failed");
                return;
            }
            let _ = std::io::copy(&mut upstream, &mut client);
        }
    }
}

#[cfg(unix)]
fn forward_http(
    upstream: &mut std::net::TcpStream,
    policy: &EgressPolicy,
    request: &crate::egress_proxy_parse::ProxyRequestKind,
) -> std::io::Result<()> {
    use std::io::Write;

    use crate::egress_proxy_parse::ProxyRequestKind;

    let ProxyRequestKind::Forward {
        method,
        host,
        port,
        path,
        headers,
        body,
    } = request
    else {
        return Ok(());
    };
    let mut head = if *port == DEFAULT_HTTP_PORT {
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n")
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n")
    };
    for (name, val) in headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(val);
        head.push_str("\r\n");
    }
    if let Some(extra) = policy.injected_headers.get(host) {
        for (name, val) in extra {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(val);
            head.push_str("\r\n");
        }
    }
    if !body.is_empty() {
        use std::fmt::Write as _;
        let _ = writeln!(head, "Content-Length: {}\r", body.len());
    }
    head.push_str("\r\n");
    let mut full = head.into_bytes();
    full.extend_from_slice(body);
    upstream.write_all(&full)?;
    upstream.flush()
}

#[cfg(unix)]
fn resolve_public_upstream(
    policy: &EgressPolicy,
    host: &EgressHost,
    port: u16,
) -> Option<SocketAddr> {
    use std::net::ToSocketAddrs;
    #[cfg(test)]
    if let Some(addr) = policy.test_upstream_override {
        return Some(addr);
    }
    let _ = policy;
    let mut addrs = (host.as_str(), port).to_socket_addrs().ok()?;
    addrs.find(|addr| is_public_routable_ip(addr.ip()))
}

#[cfg(unix)]
fn reply_error_and_close(
    stream: &mut std::os::unix::net::UnixStream,
    code: u16,
    reason: &str,
    body: &str,
) {
    use std::io::{Read, Write};

    // Drain any already-buffered client request bytes before closing so Linux
    // AF_UNIX sends clean EOF instead of ECONNRESET when rejecting early.
    if stream.set_nonblocking(true).is_ok() {
        let mut discard = [0u8; KILLED_DRAIN_BUF_BYTES];
        while matches!(stream.read(&mut discard), Ok(n) if n > 0) {}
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

#[cfg(unix)]
fn ensure_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true).mode(SOCKET_DIR_MODE);
    builder.create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(SOCKET_DIR_MODE))
}

#[cfg(unix)]
fn cleanup_stale_socket(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if !meta.file_type().is_socket() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "refusing to replace non-socket path",
        ));
    }
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            "proxy socket is already active",
        ));
    }
    std::fs::remove_file(path)
}

#[cfg(all(test, unix))]
#[path = "egress_proxy_tests.rs"]
mod tests;
