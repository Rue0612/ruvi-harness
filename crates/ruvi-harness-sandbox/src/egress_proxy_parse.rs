//! Single-parse HTTP/1.x proxy request parser and public-IP validator.
//!
//! Ensures the Egress Proxy parses `CONNECT` authorities, `http://` forward
//! URLs, and `Host` headers exactly once using [`EgressHost::parse`], rejects
//! bare newlines / obs-fold / conflicting `Host` or `Content-Length` headers
//! (closing HTTP smuggling), and blocks all non-public IP addresses (closing
//! DNS rebinding and cloud metadata SSRF).

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::net::IpAddr;

use crate::zones::{EgressHost, EgressHostError};

/// Maximum HTTP request head accepted by the Egress Proxy (16 KiB).
pub const MAX_PROXY_HEADER_BYTES: usize = 16 * 1024;
/// Default port for `HTTPS` / `CONNECT` tunnels.
pub const DEFAULT_HTTPS_PORT: u16 = 443;
/// Default port for plain `HTTP` forward proxy requests.
pub const DEFAULT_HTTP_PORT: u16 = 80;
/// Maximum HTTP request body accepted by the forward proxy (4 MiB).
const MAX_CONTENT_LENGTH_BYTES: usize = 4 * 1024 * 1024;
/// Chunk size used when incrementally reading proxy request headers.
const READ_CHUNK_BYTES: usize = 2048;

/// Returns `true` only if `ip` is a globally routable public IP address.
///
/// Rejects loopback, RFC1918 private networks, link-local / cloud metadata
/// (`169.254.0.0/16`), CGNAT (`100.64.0.0/10`), 6to4 relay (`192.88.99.0/24`),
/// multicast, documentation, benchmarking, reserved ranges, IPv6 ULA
/// (`fc00::/7`), NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`), 6to4 (`2002::/16`),
/// Teredo (`2001::/32`), IPv6 benchmarking (`2001:2::/48`), `ORCHIDv2`
/// (`2001:20::/28`), deprecated site-local (`fec0::/10`), and IPv4-mapped IPv6
/// addresses wrapping non-public IPv4 addresses.
#[must_use]
pub fn is_public_routable_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            let cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64;
            let bench = o[0] == 198 && (o[1] & 0xfe) == 18;
            let ietf = o[0] == 192 && o[1] == 0 && o[2] == 0;
            let relay_6to4 = o[0] == 192 && o[1] == 88 && o[2] == 99;
            let reserved = o[0] == 0 || o[0] >= 240;
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || cgnat
                || bench
                || ietf
                || relay_6to4
                || reserved)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_routable_ip(IpAddr::V4(mapped));
            }
            let segs = v6.segments();
            let ula = (segs[0] & 0xfe00) == 0xfc00;
            let link_local = (segs[0] & 0xffc0) == 0xfe80;
            let site_local = (segs[0] & 0xffc0) == 0xfec0;
            let doc = segs[0] == 0x2001 && segs[1] == 0x0db8;
            let teredo = segs[0] == 0x2001 && segs[1] == 0x0000;
            let bench = segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0x0000;
            let orchid = segs[0] == 0x2001 && (segs[1] & 0xfff0) == 0x0020;
            let six_to_four = segs[0] == 0x2002;
            let nat64_well_known = segs[0] == 0x0064
                && segs[1] == 0xff9b
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0;
            let nat64_local = segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0x0001;
            let discard = segs[0] == 0x0100 && segs[1] == 0;
            let reserved_zero = segs[0] == 0;
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || ula
                || link_local
                || site_local
                || doc
                || teredo
                || bench
                || orchid
                || six_to_four
                || nat64_well_known
                || nat64_local
                || discard
                || reserved_zero)
        }
    }
}

/// Parsed request target and metadata produced by [`read_proxy_request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyRequestKind {
    /// `CONNECT host:port HTTP/1.x` tunnel request.
    Connect {
        /// Strict single-parsed destination domain.
        host: EgressHost,
        /// Target TCP port.
        port: u16,
        /// Any pipelined client bytes already read after `\r\n\r\n`.
        initial_bytes: Vec<u8>,
    },
    /// Plain `HTTP/1.x` absolute-form proxy request (`http://host[:port]/...`).
    Forward {
        /// HTTP method (e.g., `GET`, `POST`).
        method: String,
        /// Strict single-parsed destination domain.
        host: EgressHost,
        /// Target TCP port.
        port: u16,
        /// Normalized request-target path + query starting with `/`.
        path: String,
        /// Sanitized non-hop-by-hop headers.
        headers: Vec<(String, String)>,
        /// Fixed-length request body.
        body: Vec<u8>,
    },
}

/// Full parsed proxy request along with its raw header block for secret scans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedProxyRequest {
    /// Parsed request kind.
    pub kind: ProxyRequestKind,
    /// Exact raw header bytes (`...\r\n\r\n`) scanned before forwarding.
    pub raw_head: Vec<u8>,
}

/// Why an inbound proxy request was rejected during parsing.
#[derive(Debug, thiserror::Error)]
pub enum ProxyParseError {
    /// Header block exceeded [`MAX_PROXY_HEADER_BYTES`].
    #[error("proxy request headers exceed {MAX_PROXY_HEADER_BYTES} bytes")]
    HeaderTooLarge,
    /// Body `Content-Length` exceeded the 4 MiB cap (`MAX_CONTENT_LENGTH_BYTES`).
    #[error("proxy request body exceeds {MAX_CONTENT_LENGTH_BYTES} bytes")]
    BodyTooLarge,
    /// Request contained an interior null byte (`\0`).
    #[error("proxy request contains a null byte")]
    NullByte,
    /// Request syntax violated strict HTTP/1.x framing rules.
    #[error("malformed proxy request: {0}")]
    MalformedRequest(&'static str),
    /// Destination host failed [`EgressHost::parse`].
    #[error(transparent)]
    InvalidHost(#[from] EgressHostError),
    /// `Host` header conflicted with request target or appeared multiple times.
    #[error("Host header mismatched target authority")]
    HostHeaderMismatch,
    /// Target port was missing, zero, or out of `1..=65535`.
    #[error("invalid target port")]
    InvalidPort,
    /// Underlying socket read error.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Reads and strictly parses a single HTTP/1.x proxy request from `reader`.
pub fn read_proxy_request<R: Read>(reader: &mut R) -> Result<ParsedProxyRequest, ProxyParseError> {
    let (raw_head, trailing) = read_header_block(reader)?;
    if raw_head.contains(&0) {
        return Err(ProxyParseError::NullByte);
    }
    let head_str = std::str::from_utf8(&raw_head)
        .map_err(|_| ProxyParseError::MalformedRequest("headers must be valid UTF-8"))?;
    let trimmed = head_str
        .strip_suffix("\r\n\r\n")
        .ok_or(ProxyParseError::MalformedRequest(
            "missing header terminator",
        ))?;
    if trimmed.contains('\n') && trimmed.split("\r\n").any(|line| line.contains('\n')) {
        return Err(ProxyParseError::MalformedRequest("bare LF forbidden"));
    }
    let mut lines = trimmed.split("\r\n");
    let request_line = lines
        .next()
        .ok_or(ProxyParseError::MalformedRequest("missing request line"))?;
    let (method, target, version) = parse_request_line(request_line)?;
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(ProxyParseError::MalformedRequest(
            "unsupported HTTP version",
        ));
    }

    let parsed_headers = parse_headers(lines)?;
    let kind = if method == "CONNECT" {
        build_connect_request(target, &parsed_headers, trailing)?
    } else {
        build_forward_request(reader, method, target, parsed_headers, trailing)?
    };
    Ok(ParsedProxyRequest { kind, raw_head })
}

fn read_header_block<R: Read>(reader: &mut R) -> Result<(Vec<u8>, Vec<u8>), ProxyParseError> {
    let mut buf = Vec::with_capacity(READ_CHUNK_BYTES);
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        if let Some(pos) = find_header_end(&buf) {
            let head_len = pos + 4;
            if head_len > MAX_PROXY_HEADER_BYTES {
                return Err(ProxyParseError::HeaderTooLarge);
            }
            let trailing = buf.split_off(head_len);
            return Ok((buf, trailing));
        }
        if buf.len() >= MAX_PROXY_HEADER_BYTES {
            return Err(ProxyParseError::HeaderTooLarge);
        }
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            return Err(ProxyParseError::MalformedRequest(
                "unexpected EOF in headers",
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_request_line(line: &str) -> Result<(&str, &str, &str), ProxyParseError> {
    let mut parts = line.split(' ');
    let method = parts
        .next()
        .filter(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_uppercase()))
        .ok_or(ProxyParseError::MalformedRequest("invalid HTTP method"))?;
    let target = parts
        .next()
        .filter(|t| !t.is_empty())
        .ok_or(ProxyParseError::MalformedRequest("missing request target"))?;
    let version = parts
        .next()
        .filter(|v| !v.is_empty())
        .ok_or(ProxyParseError::MalformedRequest("missing HTTP version"))?;
    if parts.next().is_some() {
        return Err(ProxyParseError::MalformedRequest(
            "extra tokens in request line",
        ));
    }
    Ok((method, target, version))
}

struct ParsedHeaders {
    hosts: Vec<String>,
    content_length: Option<usize>,
    passthrough: Vec<(String, String)>,
}

fn parse_headers<'a>(
    lines: impl Iterator<Item = &'a str>,
) -> Result<ParsedHeaders, ProxyParseError> {
    let mut out = ParsedHeaders {
        hosts: Vec::new(),
        content_length: None,
        passthrough: Vec::new(),
    };
    let mut nominated_hop_by_hop = BTreeSet::new();
    for line in lines {
        if line.starts_with([' ', '\t']) {
            return Err(ProxyParseError::MalformedRequest(
                "obs-fold header forbidden",
            ));
        }
        let (name, raw_val) = line
            .split_once(':')
            .ok_or(ProxyParseError::MalformedRequest("header missing colon"))?;
        if name.is_empty() || name.bytes().any(|b| b <= b' ' || b >= 0x7f) {
            return Err(ProxyParseError::MalformedRequest("invalid header name"));
        }
        let val = raw_val.trim();
        if val
            .bytes()
            .any(|b| b == 0 || (b < b' ' && b != b'\t') || b == 0x7f)
        {
            return Err(ProxyParseError::MalformedRequest("control char in header"));
        }
        let lower = name.to_ascii_lowercase();
        if lower == "transfer-encoding" {
            return Err(ProxyParseError::MalformedRequest(
                "Transfer-Encoding is not supported",
            ));
        } else if lower == "host" {
            out.hosts.push(val.to_owned());
        } else if lower == "content-length" {
            if out.content_length.is_some() {
                return Err(ProxyParseError::MalformedRequest(
                    "duplicate Content-Length",
                ));
            }
            if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
                return Err(ProxyParseError::MalformedRequest("invalid Content-Length"));
            }
            let len = val
                .parse::<usize>()
                .map_err(|_| ProxyParseError::MalformedRequest("invalid Content-Length"))?;
            if len > MAX_CONTENT_LENGTH_BYTES {
                return Err(ProxyParseError::BodyTooLarge);
            }
            out.content_length = Some(len);
        } else if lower == "connection" {
            for token in val.split(',') {
                let nominated = token.trim();
                if !nominated.is_empty() {
                    nominated_hop_by_hop.insert(nominated.to_ascii_lowercase());
                }
            }
        } else if !is_hop_by_hop(&lower) {
            out.passthrough.push((name.to_owned(), val.to_owned()));
        }
    }
    if !nominated_hop_by_hop.is_empty() {
        out.passthrough
            .retain(|(name, _)| !nominated_hop_by_hop.contains(&name.to_ascii_lowercase()));
    }
    Ok(out)
}

fn is_hop_by_hop(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailers"
            | "upgrade"
    )
}

fn build_connect_request(
    target: &str,
    headers: &ParsedHeaders,
    trailing: Vec<u8>,
) -> Result<ProxyRequestKind, ProxyParseError> {
    if headers.content_length.is_some() {
        return Err(ProxyParseError::MalformedRequest(
            "CONNECT forbids Content-Length",
        ));
    }
    let (host, port) = split_required_host_port(target)?;
    verify_host_headers(&headers.hosts, &host, port)?;
    Ok(ProxyRequestKind::Connect {
        host,
        port,
        initial_bytes: trailing,
    })
}

fn build_forward_request<R: Read>(
    reader: &mut R,
    method: &str,
    target: &str,
    headers: ParsedHeaders,
    mut body_buf: Vec<u8>,
) -> Result<ProxyRequestKind, ProxyParseError> {
    if target.starts_with("https://") {
        return Err(ProxyParseError::MalformedRequest("use CONNECT for https"));
    }
    let rest = target
        .strip_prefix("http://")
        .ok_or(ProxyParseError::MalformedRequest(
            "forward target must use http://",
        ))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_owned()),
        None => (rest, "/".to_owned()),
    };
    if authority.contains('@') {
        return Err(ProxyParseError::MalformedRequest(
            "userinfo forbidden in URL",
        ));
    }
    if path.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err(ProxyParseError::MalformedRequest("invalid request path"));
    }
    let (host, port) = split_optional_host_port(authority, DEFAULT_HTTP_PORT)?;
    verify_host_headers(&headers.hosts, &host, port)?;

    let expected_len = headers.content_length.unwrap_or(0);
    if body_buf.len() > expected_len {
        return Err(ProxyParseError::MalformedRequest(
            "unexpected pipelined body bytes",
        ));
    }
    if body_buf.len() < expected_len {
        let existing = body_buf.len();
        body_buf.resize(expected_len, 0);
        reader.read_exact(&mut body_buf[existing..])?;
    }

    Ok(ProxyRequestKind::Forward {
        method: method.to_owned(),
        host,
        port,
        path,
        headers: headers.passthrough,
        body: body_buf,
    })
}

fn split_required_host_port(authority: &str) -> Result<(EgressHost, u16), ProxyParseError> {
    let (raw_host, port_str) = authority
        .rsplit_once(':')
        .ok_or(ProxyParseError::InvalidPort)?;
    let port = parse_nonzero_port(port_str)?;
    let host = EgressHost::parse(raw_host)?;
    Ok((host, port))
}

fn split_optional_host_port(
    authority: &str,
    default_port: u16,
) -> Result<(EgressHost, u16), ProxyParseError> {
    if let Some((raw_host, port_str)) = authority.rsplit_once(':')
        && port_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok((EgressHost::parse(raw_host)?, parse_nonzero_port(port_str)?));
    }
    Ok((EgressHost::parse(authority)?, default_port))
}

fn parse_nonzero_port(port_str: &str) -> Result<u16, ProxyParseError> {
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ProxyParseError::InvalidPort);
    }
    let port = port_str
        .parse::<u16>()
        .map_err(|_| ProxyParseError::InvalidPort)?;
    if port == 0 {
        return Err(ProxyParseError::InvalidPort);
    }
    Ok(port)
}

fn verify_host_headers(
    host_headers: &[String],
    target_host: &EgressHost,
    target_port: u16,
) -> Result<(), ProxyParseError> {
    if host_headers.len() > 1 {
        return Err(ProxyParseError::HostHeaderMismatch);
    }
    if let Some(raw_header) = host_headers.first() {
        let (hdr_host, hdr_port) = split_optional_host_port(raw_header, target_port)
            .map_err(|_| ProxyParseError::HostHeaderMismatch)?;
        if &hdr_host != target_host || hdr_port != target_port {
            return Err(ProxyParseError::HostHeaderMismatch);
        }
    }
    Ok(())
}
