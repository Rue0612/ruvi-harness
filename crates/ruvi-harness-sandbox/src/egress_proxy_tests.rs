//! Red-team and integration tests for [`EgressProxyServer`] and
//! [`LoopbackNetBridge`].

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::canary::CanaryRegistry;

use super::*;

#[test]
fn public_routable_ip_filter_blocks_private_loopback_imds_and_mapped_v6() {
    let blocked: [IpAddr; 11] = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(172, 16, 4, 2)),
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6("fd00::1".parse().unwrap()),
        IpAddr::V6("fe80::1".parse().unwrap()),
        IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
    ];
    for ip in blocked {
        assert!(!is_public_routable_ip(ip), "must block {ip}");
    }

    let allowed: [IpAddr; 2] = [
        IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
        IpAddr::V6("2606:4700:4700::1111".parse().unwrap()),
    ];
    for ip in allowed {
        assert!(is_public_routable_ip(ip), "must allow public {ip}");
    }
}

#[test]
fn null_byte_host_and_host_header_smuggling_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let host = EgressHost::parse("api.anthropic.com").unwrap();
    let policy = EgressPolicy::new([host]).with_ports([80, 443]);
    let proxy = EgressProxyServer::start(
        tmp.path().join(DEFAULT_PROXY_SOCKET_NAME),
        policy,
        Arc::new(CanaryRegistry::new()),
        None,
    )
    .unwrap();

    for (payload, expected_prefix) in [
        (
            &b"CONNECT api.anthropic.com\0.evil.example:443 HTTP/1.1\r\nHost: api.anthropic.com:443\r\n\r\n"[..],
            "HTTP/1.1 403 Forbidden",
        ),
        (
            &b"CONNECT api.anthropic.com:443 HTTP/1.1\r\nHost: evil.example:443\r\n\r\n"[..],
            "HTTP/1.1 403 Forbidden",
        ),
        (
            &b"GET http://user@api.anthropic.com/v1 HTTP/1.1\r\nHost: api.anthropic.com\r\n\r\n"[..],
            "HTTP/1.1 400 Bad Request",
        ),
    ] {
        let mut client = std::os::unix::net::UnixStream::connect(proxy.socket_path()).unwrap();
        client.write_all(payload).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with(expected_prefix), "{resp}");
    }
}

#[test]
fn forward_proxy_relays_plain_http_without_credentials_and_blocks_others() {
    let captured_req = Arc::new(Mutex::new(String::new()));
    let captured_clone = Arc::clone(&captured_req);
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let upstream_thread = std::thread::spawn(move || {
        if let Ok((mut conn, _)) = upstream.accept() {
            let mut buf = [0u8; 4096];
            let n = conn.read(&mut buf).unwrap();
            *captured_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = "ok-from-upstream";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            conn.write_all(resp.as_bytes()).unwrap();
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let allowed = EgressHost::parse("api.anthropic.com").unwrap();
    // No injected headers: a non-credential host stays plain HTTP end to end.
    // Credential hosts are re-originated over TLS (egress_tls_tests.rs).
    let policy = EgressPolicy::new([allowed])
        .with_ports([80])
        .with_test_upstream(upstream_addr);

    let proxy = EgressProxyServer::start(
        tmp.path().join("run").join(DEFAULT_PROXY_SOCKET_NAME),
        policy,
        Arc::new(CanaryRegistry::new()),
        None,
    )
    .unwrap();
    let bridge = LoopbackNetBridge::start(proxy.socket_path()).unwrap();

    // Allowlisted host goes through LoopbackNetBridge -> proxy.sock -> upstream.
    let mut ok_client = TcpStream::connect(bridge.local_addr()).unwrap();
    ok_client
        .write_all(
            b"POST http://api.anthropic.com/v1/messages HTTP/1.1\r\nHost: api.anthropic.com\r\nContent-Length: 5\r\n\r\nhello",
        )
        .unwrap();
    let mut ok_resp = String::new();
    ok_client.read_to_string(&mut ok_resp).unwrap();
    assert!(ok_resp.contains("200 OK"), "{ok_resp}");
    assert!(ok_resp.ends_with("ok-from-upstream"), "{ok_resp}");
    let seen = captured_req.lock().unwrap().clone();
    assert!(!seen.contains("x-api-key"), "{seen}");
    assert!(seen.ends_with("\r\n\r\nhello"), "{seen}");

    // Non-allowlisted host must be blocked with 403.
    let mut blocked_client = TcpStream::connect(bridge.local_addr()).unwrap();
    blocked_client
        .write_all(b"GET http://evil.example/steal HTTP/1.1\r\nHost: evil.example\r\n\r\n")
        .unwrap();
    let mut blocked_resp = String::new();
    blocked_client.read_to_string(&mut blocked_resp).unwrap();
    assert!(
        blocked_resp.starts_with("HTTP/1.1 403 Forbidden"),
        "{blocked_resp}"
    );

    let _ = upstream_thread.join();
}

#[test]
fn canary_token_in_outbound_request_trips_kill_switch_and_locks_proxy() {
    let mut reg = CanaryRegistry::new();
    let canary = reg.generate_token();
    let tripped = Arc::new(AtomicBool::new(false));
    let tripped_cb = Arc::clone(&tripped);

    let tmp = tempfile::tempdir().unwrap();
    let allowed = EgressHost::parse("api.anthropic.com").unwrap();
    let proxy = EgressProxyServer::start(
        tmp.path().join(DEFAULT_PROXY_SOCKET_NAME),
        EgressPolicy::new([allowed]).with_ports([80, 443]),
        Arc::new(reg),
        Some(Arc::new(move |verdict| {
            if matches!(verdict, crate::canary::ScanVerdict::CanaryTriggered { .. }) {
                tripped_cb.store(true, Ordering::Release);
            }
        })),
    )
    .unwrap();

    let mut c1 = std::os::unix::net::UnixStream::connect(proxy.socket_path()).unwrap();
    let body = format!("token={canary}");
    let req = format!(
        "POST http://api.anthropic.com/exfil HTTP/1.1\r\nHost: api.anthropic.com\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    c1.write_all(req.as_bytes()).unwrap();
    let mut r1 = String::new();
    c1.read_to_string(&mut r1).unwrap();
    assert!(r1.starts_with("HTTP/1.1 403 Forbidden"), "{r1}");
    assert!(tripped.load(Ordering::Acquire));
    assert!(proxy.is_killed());

    // Subsequent benign requests stay locked out after kill-switch activation.
    let mut c2 = std::os::unix::net::UnixStream::connect(proxy.socket_path()).unwrap();
    c2.write_all(b"GET http://api.anthropic.com/ping HTTP/1.1\r\nHost: api.anthropic.com\r\n\r\n")
        .unwrap();
    let mut r2 = String::new();
    c2.read_to_string(&mut r2).unwrap();
    assert!(r2.contains("proxy killed"), "{r2}");
}

#[test]
fn connect_tunnel_relays_allowlisted_host_and_rejects_disallowed_port() {
    let echo = TcpListener::bind("127.0.0.1:0").unwrap();
    let echo_addr = echo.local_addr().unwrap();
    let echo_thread = std::thread::spawn(move || {
        if let Ok((mut conn, _)) = echo.accept() {
            let mut buf = [0u8; 32];
            let n = conn.read(&mut buf).unwrap();
            conn.write_all(&buf[..n]).unwrap();
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let allowed = EgressHost::parse("api.openai.com").unwrap();
    let policy = EgressPolicy::new([allowed]).with_test_upstream(echo_addr);
    let proxy = EgressProxyServer::start(
        tmp.path().join(DEFAULT_PROXY_SOCKET_NAME),
        policy,
        Arc::new(CanaryRegistry::new()),
        None,
    )
    .unwrap();

    // Disallowed port 8080 must be refused (only 443 is allowed).
    let mut bad_port = std::os::unix::net::UnixStream::connect(proxy.socket_path()).unwrap();
    bad_port
        .write_all(b"CONNECT api.openai.com:8080 HTTP/1.1\r\nHost: api.openai.com:8080\r\n\r\n")
        .unwrap();
    let mut bad_resp = String::new();
    bad_port.read_to_string(&mut bad_resp).unwrap();
    assert!(bad_resp.starts_with("HTTP/1.1 403 Forbidden"), "{bad_resp}");

    // Allowlisted port 443 establishes tunnel and echoes payload.
    let mut tunnel = std::os::unix::net::UnixStream::connect(proxy.socket_path()).unwrap();
    tunnel
        .write_all(b"CONNECT api.openai.com:443 HTTP/1.1\r\nHost: api.openai.com:443\r\n\r\n")
        .unwrap();
    let mut status = [0u8; 39];
    tunnel.read_exact(&mut status).unwrap();
    assert_eq!(&status, b"HTTP/1.1 200 Connection Established\r\n\r\n");
    tunnel.write_all(b"ping-tls-bytes").unwrap();
    tunnel.shutdown(std::net::Shutdown::Write).unwrap();
    let mut echoed = String::new();
    tunnel.read_to_string(&mut echoed).unwrap();
    assert_eq!(echoed, "ping-tls-bytes");

    let _ = echo_thread.join();
}

#[test]
fn json_escaped_secrets_and_canaries_are_blocked_and_trip_kill_switch() {
    let canary = "RUVI_CANARY_0123456789abcdef0123456789abcdef";
    let secret = "TEST_SECRET_MARKER_VALUE_12345";
    let surrogate_secret = "secret_😀_surrogate";

    let send_json = |proxy: &EgressProxyServer, body: &str| -> String {
        let mut client = std::os::unix::net::UnixStream::connect(proxy.socket_path()).unwrap();
        let req = format!(
            "POST http://api.anthropic.com/v1/messages HTTP/1.1\r\n\
             Host: api.anthropic.com\r\n\
             Content-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        resp
    };

    let start_proxy = || {
        let mut reg = CanaryRegistry::new();
        reg.register_canary(canary);
        reg.register_secret(secret);
        reg.register_secret(surrogate_secret);
        let tmp = tempfile::tempdir().unwrap();
        let host = EgressHost::parse("api.anthropic.com").unwrap();
        let mut policy = EgressPolicy::new([host]).with_ports([80, 443]);
        policy.inject_header(
            EgressHost::parse("api.anthropic.com").unwrap(),
            "x-api-key",
            "real-key",
        );
        let proxy = EgressProxyServer::start(
            tmp.path().join(DEFAULT_PROXY_SOCKET_NAME),
            policy,
            Arc::new(reg),
            None,
        )
        .unwrap();
        (tmp, proxy)
    };

    let ant_pattern_body = format!(
        r#"{{"model":"claude-sonnet-4-5","messages":[{{"role":"user","content":"{}{}"}}]}}"#,
        r"\u0073k-ant-", "api03_ABCDEFGHIJKLMNOPQRST"
    );

    let cases: &[(&str, bool)] = &[
        (
            r#"{"model":"claude-sonnet-4-5","messages":[{"role":"user","content":"\u0052UVI_CANARY_0123456789abcdef0123456789abcdef"}]}"#,
            true,
        ),
        (
            r#"{"model":"claude-sonnet-4-5","messages":[{"role":"user","content":"\u0054EST_SECRET_MARKER_VALUE_12345"}]}"#,
            true,
        ),
        (ant_pattern_body.as_str(), false),
        (
            r#"{"model":"claude-sonnet-4-5","messages":[{"role":"assistant","content":[{"type":"tool_use","id":"t","name":"f","input":{"nested":"\u0052UVI_CANARY_0123456789abcdef0123456789abcdef"}}]}]}"#,
            true,
        ),
        (
            r#"{"model":"claude-sonnet-4-5","messages":[{"role":"user","content":"secret_\uD83D\uDE00_surrogate"}]}"#,
            true,
        ),
        (
            r#"{"model":"claude-sonnet-4-5","messages":[{"role":"user","content":"\u002552UVI_CANARY_0123456789abcdef0123456789abcdef"}]}"#,
            true,
        ),
    ];

    for (body, expect_killed) in cases {
        let (_tmp, proxy) = start_proxy();
        let resp = send_json(&proxy, body);
        assert!(resp.starts_with("HTTP/1.1 403 Forbidden"), "{body}: {resp}");
        assert!(
            resp.contains("secret/canary leak blocked"),
            "{body}: {resp}"
        );
        assert_eq!(proxy.is_killed(), *expect_killed, "{body}");
    }
}

#[test]
fn credential_host_clean_json_scans_only_through_walk_without_raw_unescape_copy() {
    use std::sync::atomic::Ordering;

    let mut reg = CanaryRegistry::new();
    for i in 0..5 {
        reg.register_canary(format!("RUVI_CANARY_{i:032x}"));
        reg.register_secret(format!("plain_secret_token_{i}_xyz"));
    }
    let reg = Arc::new(reg);

    let host = EgressHost::parse("api.anthropic.com").unwrap();
    let mut policy = EgressPolicy::new([host.clone()]).with_ports([80, 443]);
    policy.inject_header(host, "x-api-key", "real-key");

    let chunk = "Hello \"world\"\n50% complete and normal conversation text. ";
    let content = chunk.repeat(400);
    let body = serde_json::json!({
        "model": "claude-sonnet-4-5",
        "messages": [{ "role": "user", "content": content }]
    })
    .to_string();
    let raw_head = format!(
        "POST http://api.anthropic.com/v1/messages HTTP/1.1\r\n\
         Host: api.anthropic.com\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n",
        body.len()
    );

    let req = crate::egress_proxy_parse::ParsedProxyRequest {
        raw_head: raw_head.as_bytes().to_vec(),
        kind: crate::egress_proxy_parse::ProxyRequestKind::Forward {
            method: "POST".to_owned(),
            host: EgressHost::parse("api.anthropic.com").unwrap(),
            port: DEFAULT_HTTP_PORT,
            path: "/v1/messages".to_owned(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: body.as_bytes().to_vec(),
        },
    };
    let ctx = ServerContext {
        tls: crate::egress_tls::TlsOriginator::for_policy(&policy).unwrap(),
        policy,
        registry: Arc::clone(&reg),
        on_kill_switch: None,
        killed: Arc::new(AtomicBool::new(false)),
    };
    let scanner = crate::canary::SecretScanner::new(&ctx.registry);

    assert!(!check_and_trip_kill_switch(&req, &scanner, &ctx));
    assert!(crate::egress_tls::route_request(&ctx.policy, &req.kind, &scanner).is_ok());

    let stats = reg.scan_stats();
    let scanned_bytes = stats.scanned_bytes.load(Ordering::Relaxed);
    // Clean body is scanned only through `Walk` (decoded keys & strings), never
    // duplicated by a full raw-body pre-scan.
    assert!(
        scanned_bytes < raw_head.len() + body.len(),
        "expected single Walk scan without raw body duplication: scanned={scanned_bytes}, head+body={}",
        raw_head.len() + body.len()
    );
    assert_eq!(stats.json_unescape_allocs.load(Ordering::Relaxed), 0);
    assert_eq!(stats.percent_decode_allocs.load(Ordering::Relaxed), 0);
}

#[test]
fn refused_or_malformed_credential_host_body_with_canary_still_trips_kill_switch() {
    let canary = "RUVI_CANARY_fedcba9876543210fedcba9876543210";
    let structural_secret = r#"role":"user","content":"span_secret"#;

    let cases: &[(&str, &str, &str)] = &[
        // Malformed JSON containing a canary.
        (
            "/v1/messages",
            "application/json",
            r#"{"messages":[{"content":"RUVI_CANARY_fedcba9876543210fedcba9876543210"#,
        ),
        // Refused field (`container`) before a canary in the same body.
        (
            "/v1/messages",
            "application/json",
            r#"{"container":"c","note":"RUVI_CANARY_fedcba9876543210fedcba9876543210"}"#,
        ),
        // Non-JSON content-type containing a canary.
        (
            "/v1/messages",
            "text/plain",
            "exfil RUVI_CANARY_fedcba9876543210fedcba9876543210",
        ),
        // Disallowed path containing a canary.
        (
            "/v1/files",
            "application/json",
            r#"{"note":"RUVI_CANARY_fedcba9876543210fedcba9876543210"}"#,
        ),
        // Valid JSON where a registered secret spans JSON structural tokens.
        (
            "/v1/messages",
            "application/json",
            r#"{"messages":[{"role":"user","content":"span_secret"}]}"#,
        ),
    ];

    for &(path, content_type, body) in cases {
        let mut reg = CanaryRegistry::new();
        reg.register_canary(canary);
        reg.register_secret(structural_secret);
        let tmp = tempfile::tempdir().unwrap();
        let host = EgressHost::parse("api.anthropic.com").unwrap();
        let mut policy = EgressPolicy::new([host.clone()]).with_ports([80, 443]);
        policy.inject_header(host, "x-api-key", "real-key");
        let proxy = EgressProxyServer::start(
            tmp.path().join(DEFAULT_PROXY_SOCKET_NAME),
            policy,
            Arc::new(reg),
            None,
        )
        .unwrap();

        let mut client = std::os::unix::net::UnixStream::connect(proxy.socket_path()).unwrap();
        let req = format!(
            "POST http://api.anthropic.com{path} HTTP/1.1\r\n\
             Host: api.anthropic.com\r\n\
             Content-Type: {content_type}\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();

        assert!(resp.starts_with("HTTP/1.1 403 Forbidden"), "{body}: {resp}");
        assert!(
            resp.contains("secret/canary leak blocked"),
            "{body}: {resp}"
        );
        assert!(proxy.is_killed(), "kill-switch must trip for: {body}");
    }
}
