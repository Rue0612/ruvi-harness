//! Plain-HTTP absolute-form forwarding for the egress proxy (Ruvi ADR 0015).

use crate::egress_proxy::EgressPolicy;
use crate::egress_proxy_parse::DEFAULT_HTTP_PORT;

pub(crate) fn forward_http(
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
