//! Allowlist and credential-injection policy enforced by
//! [`crate::egress_proxy::EgressProxyServer`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
#[cfg(test)]
use std::net::SocketAddr;

use crate::egress_proxy_parse::DEFAULT_HTTPS_PORT;
use crate::zones::EgressHost;

/// Replacement placeholder shown in [`fmt::Debug`] for sensitive header values.
const REDACTED_VALUE: &str = "[REDACTED]";

/// Allowlist policy enforced by [`crate::egress_proxy::EgressProxyServer`].
#[derive(Clone, PartialEq, Eq)]
pub struct EgressPolicy {
    /// Strict ASCII domains permitted for outbound connections.
    pub allowed_hosts: BTreeSet<EgressHost>,
    /// Permitted destination TCP ports (defaults to `[443]`).
    pub allowed_ports: BTreeSet<u16>,
    /// Proxy-side headers (such as API keys) per credential host. Agents send
    /// plain `http://` requests to these hosts and the proxy re-originates them
    /// over TLS with these headers, so agents never hold raw credentials.
    pub injected_headers: BTreeMap<EgressHost, Vec<(String, String)>>,
    #[cfg(test)]
    pub(crate) test_upstream_override: Option<SocketAddr>,
    #[cfg(test)]
    pub(crate) test_tls_roots: Vec<rustls::pki_types::CertificateDer<'static>>,
}

impl fmt::Debug for EgressPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted: BTreeMap<&EgressHost, Vec<(&str, &str)>> = self
            .injected_headers
            .iter()
            .map(|(host, headers)| {
                let pairs = headers
                    .iter()
                    .map(|(name, _)| (name.as_str(), REDACTED_VALUE))
                    .collect();
                (host, pairs)
            })
            .collect();
        f.debug_struct("EgressPolicy")
            .field("allowed_hosts", &self.allowed_hosts)
            .field("allowed_ports", &self.allowed_ports)
            .field("injected_headers", &redacted)
            .finish_non_exhaustive()
    }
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
            #[cfg(test)]
            test_tls_roots: Vec::new(),
        }
    }

    /// Replaces the allowed destination port set.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_ports(mut self, ports: impl IntoIterator<Item = u16>) -> Self {
        self.allowed_ports = ports.into_iter().collect();
        self
    }

    /// Registers a header injected by the proxy when forwarding to `host`,
    /// which makes `host` a credential host (harness ADR 0002): forward requests
    /// to it are re-originated over TLS on port `443`, and the injected header
    /// replaces any agent header of the same name.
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

    /// Returns `true` when the proxy injects headers for `host`.
    #[must_use]
    pub fn is_credential_host(&self, host: &EgressHost) -> bool {
        self.injected_headers.contains_key(host)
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
