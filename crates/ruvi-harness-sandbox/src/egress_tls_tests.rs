//! Tests for credential-host TLS re-origination (harness ADR 0002).
//!
//! The end-to-end tests run a local TLS server with the throwaway certificates
//! in `testdata/` and point the proxy at it, so they check what really leaves
//! the proxy after decryption: the injected credential, never the agent's.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

use super::*;
use crate::canary::CanaryRegistry;
use crate::egress_proxy::{DEFAULT_PROXY_SOCKET_NAME, EgressProxyServer};

const TEST_CA_PEM: &[u8] = include_bytes!("testdata/tls-test-ca.pem");
const TEST_LEAF_PEM: &[u8] = include_bytes!("testdata/tls-test-leaf.pem");
const TEST_LEAF_KEY_PEM: &[u8] = include_bytes!("testdata/tls-test-leaf.key.pem");
const CREDENTIAL_HOST: &str = "api.anthropic.com";
const REAL_TOKEN: &str = "Bearer real-host-token-0001";
const UPSTREAM_BODY: &str = "ok-from-tls-upstream";

fn host(name: &str) -> EgressHost {
    EgressHost::parse(name).unwrap()
}

fn credential_policy() -> EgressPolicy {
    let mut policy = EgressPolicy::new([host(CREDENTIAL_HOST)]);
    policy.inject_header(host(CREDENTIAL_HOST), "Authorization", REAL_TOKEN);
    policy
}

fn forward(name: &str, port: u16) -> ProxyRequestKind {
    ProxyRequestKind::Forward {
        method: "POST".to_owned(),
        host: host(name),
        port,
        path: "/v1/messages".to_owned(),
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: b"{}".to_vec(),
    }
}

#[test]
fn credential_host_forward_is_dialed_over_tls_on_the_https_port() {
    let policy = credential_policy();
    let kind = forward(CREDENTIAL_HOST, DEFAULT_HTTP_PORT);
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    let route = route_request(&policy, &kind, &scanner).unwrap();
    assert_eq!(route.port, DEFAULT_HTTPS_PORT);
    assert!(route.tls);
}

#[test]
fn credential_host_forward_on_another_port_is_denied() {
    // An explicit port would let an agent pick a cleartext or odd upstream.
    let policy = credential_policy().with_ports([DEFAULT_HTTPS_PORT, 8080]);
    let kind = forward(CREDENTIAL_HOST, 8080);
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    assert!(route_request(&policy, &kind, &scanner).is_err());
}

#[test]
fn connect_to_a_credential_host_is_denied() {
    // The proxy cannot check a request inside an opaque tunnel.
    let policy = credential_policy();
    let kind = ProxyRequestKind::Connect {
        host: host(CREDENTIAL_HOST),
        port: DEFAULT_HTTPS_PORT,
        initial_bytes: Vec::new(),
    };
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    assert!(route_request(&policy, &kind, &scanner).is_err());
}

#[test]
fn credential_host_forward_outside_the_request_rules_is_denied() {
    let policy = credential_policy();
    let mut kind = forward(CREDENTIAL_HOST, DEFAULT_HTTP_PORT);
    if let ProxyRequestKind::Forward { path, .. } = &mut kind {
        "/v1/files".clone_into(path);
    }
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    assert!(route_request(&policy, &kind, &scanner).is_err());
}

#[test]
fn plain_forward_to_a_credential_free_host_keeps_its_port_and_allowlist() {
    let policy = EgressPolicy::new([host("example.com")]);
    let kind = forward("example.com", DEFAULT_HTTP_PORT);
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    // Port 80 is not allowlisted by default, and no TLS upgrade applies.
    assert!(route_request(&policy, &kind, &scanner).is_err());
    let policy = policy.with_ports([DEFAULT_HTTP_PORT]);
    let route = route_request(&policy, &kind, &scanner).unwrap();
    assert_eq!((route.port, route.tls), (DEFAULT_HTTP_PORT, false));
}

#[test]
fn injected_headers_replace_agent_headers_case_insensitively() {
    let agent = vec![
        ("authorization".to_owned(), "Bearer placeholder".to_owned()),
        ("AUTHORIZATION".to_owned(), "Bearer second".to_owned()),
        ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
    ];
    let injected = vec![("Authorization".to_owned(), REAL_TOKEN.to_owned())];
    let merged = merge_injected_headers(&agent, &injected);
    assert_eq!(
        merged,
        vec![
            ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
            ("Authorization".to_owned(), REAL_TOKEN.to_owned()),
        ]
    );
}

#[test]
fn agent_credentials_never_travel_next_to_the_injected_one() {
    let agent = [
        ("X-Api-Key", "other"),
        ("x_api_key", "other"),
        ("Cookie", "session=other"),
        ("anthropic-beta", "effort-2025-11-24"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()));
    let injected = vec![("Authorization".to_owned(), REAL_TOKEN.to_owned())];
    let merged = merge_injected_headers(&agent, &injected);
    let names: Vec<&str> = merged.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["anthropic-beta", "Authorization"]);
}

#[test]
fn a_host_without_injected_headers_keeps_the_agents_own_credential() {
    let agent = vec![("authorization".to_owned(), "Bearer own".to_owned())];
    assert_eq!(merge_injected_headers(&agent, &[]), agent);
}

/// Local TLS server for `CREDENTIAL_HOST`; returns its address, the decrypted
/// request it received (empty when the handshake failed), and its thread.
fn spawn_tls_upstream() -> (SocketAddr, Arc<Mutex<String>>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(String::new()));
    let seen_clone = Arc::clone(&seen);
    let config = Arc::new(test_server_config());
    let handle = std::thread::spawn(move || {
        let Ok((tcp, _)) = listener.accept() else {
            return;
        };
        let conn = ServerConnection::new(config).unwrap();
        let mut tls = StreamOwned::new(conn, tcp);
        let mut buf = [0u8; 4096];
        let Ok(n) = tls.read(&mut buf) else {
            return;
        };
        *seen_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).into_owned();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{UPSTREAM_BODY}",
            UPSTREAM_BODY.len()
        );
        let _ = tls.write_all(resp.as_bytes());
        tls.conn.send_close_notify();
        let _ = tls.flush();
    });
    (addr, seen, handle)
}

#[expect(deprecated, reason = "same ring provider as the proxy itself")]
fn test_server_config() -> ServerConfig {
    let certs = vec![CertificateDer::from_pem_slice(TEST_LEAF_PEM).unwrap()];
    let key = PrivateKeyDer::from_pem_slice(TEST_LEAF_KEY_PEM).unwrap();
    ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap()
}

fn send_through_proxy(policy: EgressPolicy, request: &[u8]) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let proxy = EgressProxyServer::start(
        tmp.path().join("run").join(DEFAULT_PROXY_SOCKET_NAME),
        policy,
        Arc::new(CanaryRegistry::new()),
        None,
    )
    .unwrap();
    let mut client = UnixStream::connect(proxy.socket_path()).unwrap();
    client.write_all(request).unwrap();
    let mut resp = String::new();
    let _ = client.read_to_string(&mut resp);
    resp
}

const AGENT_REQUEST: &[u8] = b"POST http://api.anthropic.com/v1/messages HTTP/1.1\r\n\
Host: api.anthropic.com\r\nauthorization: Bearer placeholder\r\n\
Content-Type: application/json\r\nContent-Length: 13\r\n\r\n{\"stream\":1}\n";

#[test]
fn credential_request_reaches_upstream_over_tls_with_only_the_real_token() {
    let (addr, seen, upstream) = spawn_tls_upstream();
    let mut policy = credential_policy().with_test_upstream(addr);
    policy.test_tls_roots = vec![CertificateDer::from_pem_slice(TEST_CA_PEM).unwrap()];

    let resp = send_through_proxy(policy, AGENT_REQUEST);
    upstream.join().unwrap();

    assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
    assert!(resp.ends_with(UPSTREAM_BODY), "{resp}");
    let seen = seen.lock().unwrap().clone();
    assert!(seen.starts_with("POST /v1/messages HTTP/1.1\r\n"), "{seen}");
    assert!(
        seen.contains(&format!("Authorization: {REAL_TOKEN}\r\n")),
        "{seen}"
    );
    assert!(!seen.contains("placeholder"), "{seen}");
    assert!(seen.ends_with("\r\n\r\n{\"stream\":1}\n"), "{seen}");
}

#[test]
fn untrusted_upstream_certificate_fails_closed_before_the_token_is_sent() {
    // Without the test CA the bundled Mozilla roots reject the test server.
    let (addr, seen, upstream) = spawn_tls_upstream();
    let policy = credential_policy().with_test_upstream(addr);

    let resp = send_through_proxy(policy, AGENT_REQUEST);
    upstream.join().unwrap();

    assert!(resp.starts_with("HTTP/1.1 502 Bad Gateway"), "{resp}");
    assert!(seen.lock().unwrap().is_empty());
}
