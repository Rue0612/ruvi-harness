//! TLS re-origination for credential hosts (harness ADR 0002, Ruvi ADR 0015).
//!
//! A credential host is an allowlisted host with proxy-injected headers (such
//! as an API key or OAuth bearer token). A Zone A agent reaches it with a plain
//! `http://host/...` forward request; the proxy, never the agent, opens TLS to
//! `host:443`, verifies the certificate against the bundled Mozilla roots, and
//! writes the request with the injected headers replacing any agent-supplied
//! header of the same name. The credential therefore never enters the sandbox
//! and never crosses the network in cleartext. The proxy reads every request to
//! a credential host ([`crate::egress_request_rules`], harness ADR 0014), so it
//! refuses a `CONNECT` tunnel there.

use std::io;
#[cfg(feature = "tls")]
use std::io::Write;
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
#[cfg(feature = "tls")]
use std::sync::Arc;

#[cfg(all(test, feature = "tls"))]
use rustls::pki_types::CertificateDer;
#[cfg(feature = "tls")]
use rustls::pki_types::ServerName;
#[cfg(feature = "tls")]
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::canary::{ScanVerdict, SecretScanner};
use crate::egress_proxy::EgressPolicy;
use crate::egress_proxy_parse::{DEFAULT_HTTP_PORT, DEFAULT_HTTPS_PORT, ProxyRequestKind};
use crate::egress_request_rules::RequestRuleError;
use crate::zones::EgressHost;

/// Request headers that can sign in to an LLM API.
const CREDENTIAL_HEADERS: &[&str] = &["authorization", "x-api-key", "cookie"];

/// Where the proxy sends an allowlisted request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UpstreamRoute<'a> {
    /// Destination host.
    pub host: &'a EgressHost,
    /// Destination TCP port actually dialed.
    pub port: u16,
    /// `true` when the proxy re-originates the request over TLS.
    pub tls: bool,
}

/// Why [`route_request`] refused an outbound request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RouteError {
    /// Denied by policy or credential-host structural rules.
    Denied(&'static str),
    /// A decoded JSON string or key triggered the secret/canary scanner.
    SecretLeak(ScanVerdict),
}

/// Picks the upstream for `kind`, or the reason it is denied.
///
/// Forward requests to a credential host must target the plain HTTP port, pass
/// the request rules, and are dialed on [`DEFAULT_HTTPS_PORT`] over TLS; a
/// tunnel there is denied. Every other request keeps its own port. The allowlist is checked against the port actually dialed.
pub(crate) fn route_request<'a>(
    policy: &EgressPolicy,
    kind: &'a ProxyRequestKind,
    scanner: &SecretScanner<'_>,
) -> Result<UpstreamRoute<'a>, RouteError> {
    let route = match kind {
        ProxyRequestKind::Connect { host, .. } if policy.is_credential_host(host) => {
            return Err(RouteError::Denied(
                "credential hosts take no tunnel; use plain http://",
            ));
        }
        ProxyRequestKind::Forward {
            method,
            host,
            port,
            path,
            headers,
            body,
        } if policy.is_credential_host(host) => {
            if *port != DEFAULT_HTTP_PORT {
                return Err(RouteError::Denied(
                    "credential hosts take plain http:// on the default port",
                ));
            }
            crate::egress_request_rules::check_request(method, path, headers, body, scanner)
                .map_err(|err| match err {
                    RequestRuleError::Refused(reason) => RouteError::Denied(reason),
                    RequestRuleError::SecretLeak(verdict) => RouteError::SecretLeak(verdict),
                })?;
            UpstreamRoute {
                host,
                port: DEFAULT_HTTPS_PORT,
                tls: true,
            }
        }
        ProxyRequestKind::Forward { host, port, .. }
        | ProxyRequestKind::Connect { host, port, .. } => UpstreamRoute {
            host,
            port: *port,
            tls: false,
        },
    };
    if policy.is_allowed(route.host, route.port) {
        Ok(route)
    } else {
        Err(RouteError::Denied("egress host/port denied"))
    }
}

/// TLS client configuration shared by every re-originated request.
#[cfg(feature = "tls")]
#[derive(Clone, Debug)]
pub(crate) struct TlsOriginator {
    config: Arc<ClientConfig>,
}

#[cfg(feature = "tls")]
impl TlsOriginator {
    /// Trusts the bundled Mozilla root certificates (`webpki-roots`).
    pub(crate) fn with_bundled_roots() -> io::Result<Self> {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Self::with_roots(roots)
    }

    /// Trusts only `certs` (test CAs).
    #[cfg(test)]
    pub(crate) fn with_test_roots(certs: &[CertificateDer<'static>]) -> io::Result<Self> {
        let mut roots = RootCertStore::empty();
        for cert in certs {
            roots.add(cert.clone()).map_err(io::Error::other)?;
        }
        Self::with_roots(roots)
    }

    #[expect(
        deprecated,
        reason = "ring lacks post-quantum key exchange; aws-lc-rs carries the OpenSSL license, \
                  outside deny.toml (harness ADR 0002)"
    )]
    fn with_roots(roots: RootCertStore) -> io::Result<Self> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            config: Arc::new(config),
        })
    }

    /// Picks the roots for `policy` (test roots only under `cfg(test)`).
    pub(crate) fn for_policy(policy: &EgressPolicy) -> io::Result<Self> {
        #[cfg(test)]
        if !policy.test_tls_roots.is_empty() {
            return Self::with_test_roots(&policy.test_tls_roots);
        }
        let _ = policy;
        Self::with_bundled_roots()
    }

    fn connect(
        &self,
        host: &EgressHost,
        tcp: TcpStream,
    ) -> io::Result<StreamOwned<ClientConnection, TcpStream>> {
        let name = ServerName::try_from(host.as_str().to_owned())
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        let conn =
            ClientConnection::new(Arc::clone(&self.config), name).map_err(io::Error::other)?;
        Ok(StreamOwned::new(conn, tcp))
    }
}

/// Stub originator compiled when the `tls` feature is disabled.
#[cfg(not(feature = "tls"))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct TlsOriginator;

#[cfg(not(feature = "tls"))]
impl TlsOriginator {
    /// Returns a stub originator; TLS requests fail closed at relay time.
    pub(crate) fn for_policy(_policy: &EgressPolicy) -> io::Result<Self> {
        Ok(Self)
    }
}

/// Sends a forward request to a credential host over TLS and streams the
/// response back to `client`.
#[cfg(feature = "tls")]
pub(crate) fn relay_over_tls(
    mut client: UnixStream,
    upstream: TcpStream,
    originator: &TlsOriginator,
    policy: &EgressPolicy,
    request: &ProxyRequestKind,
) {
    let ProxyRequestKind::Forward { host, .. } = request else {
        return;
    };
    let sent = originator.connect(host, upstream).and_then(|mut tls| {
        let injected = policy
            .injected_headers
            .get(host)
            .map_or(&[][..], Vec::as_slice);
        crate::egress_forward::forward_http(&mut tls, request, injected)?;
        tls.flush()?;
        Ok(tls)
    });
    match sent {
        Ok(tls) => {
            // A peer that closes without `close_notify` ends the copy with an
            // error after every byte it sent was already relayed.
            let _ = io::copy(
                &mut io::Read::take(tls, crate::egress_proxy::MAX_UPSTREAM_RESPONSE_BYTES),
                &mut client,
            );
        }
        Err(_) => crate::egress_proxy::reply_error_and_close(
            &mut client,
            502,
            "Bad Gateway",
            "upstream TLS failed",
        ),
    }
}

/// Fails closed when the `tls` feature is not compiled in.
#[cfg(not(feature = "tls"))]
pub(crate) fn relay_over_tls(
    mut client: UnixStream,
    _upstream: TcpStream,
    _originator: &TlsOriginator,
    _policy: &EgressPolicy,
    _request: &ProxyRequestKind,
) {
    crate::egress_proxy::reply_error_and_close(
        &mut client,
        502,
        "Bad Gateway",
        "upstream TLS unavailable",
    );
}

/// Agent headers without any credential, followed by the injected ones.
///
/// Only the user's own credential may reach a credential host, so the agent's
/// other ways to sign in are dropped too. Names compare case-insensitively
/// (RFC 9110), with `_` read as `-`, as some servers do. Without injected
/// headers the host is not a credential host, and nothing is dropped.
pub(crate) fn merge_injected_headers(
    agent: &[(String, String)],
    injected: &[(String, String)],
) -> Vec<(String, String)> {
    if injected.is_empty() {
        return agent.to_vec();
    }
    let normalized = |name: &str| name.to_ascii_lowercase().replace('_', "-");
    let dropped: Vec<String> = CREDENTIAL_HEADERS
        .iter()
        .copied()
        .chain(injected.iter().map(|(name, _)| name.as_str()))
        .map(normalized)
        .collect();
    agent
        .iter()
        .filter(|(name, _)| !dropped.contains(&normalized(name)))
        .chain(injected)
        .cloned()
        .collect()
}

#[cfg(all(test, feature = "tls"))]
#[path = "egress_tls_tests.rs"]
mod tests;
