//! `Content-Length` framing of JSON-RPC messages, the same as LSP, used on the
//! plugin's stdin and stdout.

use std::io;

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Largest message accepted, in bytes; Ruvi's `plugin_host.max_message_len`
/// default.
pub const MAX_MESSAGE_LEN: usize = 8 * 1024 * 1024;
/// Longest single header line accepted, in bytes.
pub const MAX_HEADER_LINE_LEN: usize = 8 * 1024;
/// Most header lines accepted in one message.
pub const MAX_HEADER_LINES: usize = 32;

const CONTENT_LENGTH: &str = "content-length";

/// Reads one message. Answers `None` at end of input before a header starts.
pub async fn read_message<R: AsyncBufRead + Unpin>(reader: &mut R) -> io::Result<Option<Value>> {
    let Some(length) = read_content_length(reader).await? else {
        return Ok(None);
    };
    if length > MAX_MESSAGE_LEN {
        return Err(invalid("message larger than the limit"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(io::Error::from)
}

/// Reads the header block of one message and returns its `Content-Length`,
/// or `None` at end of input before any header bytes arrive.
async fn read_content_length<R: AsyncBufRead + Unpin>(reader: &mut R) -> io::Result<Option<usize>> {
    let mut length = None;
    let mut header_lines = 0usize;
    let mut first = true;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let read = (&mut *reader)
            .take(MAX_HEADER_LINE_LEN as u64 + 1)
            .read_until(b'\n', &mut buf)
            .await?;
        if read == 0 {
            return if first {
                Ok(None)
            } else {
                Err(invalid("input ended inside a header"))
            };
        }
        first = false;
        if buf.len() > MAX_HEADER_LINE_LEN {
            return Err(invalid("header line larger than the limit"));
        }
        let Some(without_lf) = buf.strip_suffix(b"\n") else {
            return Err(invalid("input ended inside a header"));
        };
        let header = without_lf.strip_suffix(b"\r").unwrap_or(without_lf);
        if header.is_empty() {
            break;
        }
        header_lines += 1;
        if header_lines > MAX_HEADER_LINES {
            return Err(invalid("too many header lines"));
        }
        let header =
            std::str::from_utf8(header).map_err(|_| invalid("header is not valid UTF-8"))?;
        let Some((name, value)) = header.split_once(':') else {
            return Err(invalid("malformed header"));
        };
        if name.trim_ascii().eq_ignore_ascii_case(CONTENT_LENGTH) {
            if length.is_some() {
                return Err(invalid("duplicate Content-Length header"));
            }
            length = Some(parse_content_length(value)?);
        }
    }
    let Some(length) = length else {
        return Err(invalid("missing Content-Length"));
    };
    Ok(Some(length))
}

/// Parses a `Content-Length` header value as strict ASCII decimal digits.
fn parse_content_length(raw: &str) -> io::Result<usize> {
    let value = raw.trim_ascii();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("bad Content-Length"));
    }
    value
        .parse::<usize>()
        .map_err(|_| invalid("bad Content-Length"))
}

/// Writes one message, header and body in one call.
pub async fn write_message<W: AsyncWrite + Unpin>(
    writer: &mut W,
    message: &Value,
) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    let mut frame = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    frame.extend_from_slice(&body);
    writer.write_all(&frame).await?;
    writer.flush().await
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "framing_tests.rs"]
mod tests;
