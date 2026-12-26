//! Platform-independent bounded newline-delimited frame reader.
//!
//! Reads a single `\n`-delimited frame from any [`BufRead`] without buffering
//! more than `max_bytes + 2` bytes, enforcing an exact payload bound that
//! excludes a trailing `\n` byte.

use std::io::{self, BufRead, Read};

/// Outcome of reading a single bounded newline-delimited frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundedLine<T> {
    /// A complete line (or the final bytes before EOF) whose payload does not
    /// exceed `max_bytes`.
    Line(T),
    /// The reader reached EOF before any bytes arrived.
    Eof,
    /// The line's payload (excluding a trailing `\n`) exceeded `max_bytes`.
    TooLong,
}

/// Reads one newline-delimited frame into `buf` without buffering more than
/// `max_bytes + 2` bytes.
///
/// Clears `buf` on entry so callers can reuse a single allocation across reads.
/// The payload length check excludes a single trailing `\n` byte, while `buf`
/// preserves the raw bytes (including any trailing `\n`) for verbatim
/// forwarding.
pub fn read_bounded_bytes<'a>(
    reader: &mut impl BufRead,
    buf: &'a mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<BoundedLine<&'a [u8]>> {
    buf.clear();
    // One extra byte for a trailing `\n`, plus one more to detect an oversized
    // payload without buffering unbounded input.
    let cap = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(2);
    let read = reader.by_ref().take(cap).read_until(b'\n', buf)?;
    if read == 0 {
        return Ok(BoundedLine::Eof);
    }
    let payload = buf.strip_suffix(b"\n").unwrap_or(buf);
    if payload.len() > max_bytes {
        return Ok(BoundedLine::TooLong);
    }
    Ok(BoundedLine::Line(buf.as_slice()))
}

/// Reads one newline-delimited UTF-8 line without buffering more than
/// `max_bytes + 2` bytes.
///
/// Strips a single trailing `\n` byte if present and returns an
/// [`io::ErrorKind::InvalidData`] error when the line is not valid UTF-8.
pub fn read_bounded_line(
    reader: &mut impl BufRead,
    max_bytes: usize,
) -> io::Result<BoundedLine<String>> {
    let mut raw = Vec::new();
    match read_bounded_bytes(reader, &mut raw, max_bytes)? {
        BoundedLine::Eof => return Ok(BoundedLine::Eof),
        BoundedLine::TooLong => return Ok(BoundedLine::TooLong),
        BoundedLine::Line(_) => {}
    }
    if raw.last() == Some(&b'\n') {
        raw.pop();
    }
    let text =
        String::from_utf8(raw).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(BoundedLine::Line(text))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn exact_limit_with_newline() {
        let mut bytes_reader = Cursor::new(b"12345\n");
        let mut buf = b"stale".to_vec();
        assert_eq!(
            read_bounded_bytes(&mut bytes_reader, &mut buf, 5).unwrap(),
            BoundedLine::Line(b"12345\n".as_slice())
        );
        assert_eq!(
            read_bounded_bytes(&mut bytes_reader, &mut buf, 5).unwrap(),
            BoundedLine::Eof
        );

        let mut str_reader = Cursor::new(b"12345\n");
        assert_eq!(
            read_bounded_line(&mut str_reader, 5).unwrap(),
            BoundedLine::Line("12345".to_owned())
        );
        assert_eq!(
            read_bounded_line(&mut str_reader, 5).unwrap(),
            BoundedLine::Eof
        );
    }

    #[test]
    fn exact_limit_at_eof_without_newline() {
        let mut bytes_reader = Cursor::new(b"12345");
        let mut buf = Vec::new();
        assert_eq!(
            read_bounded_bytes(&mut bytes_reader, &mut buf, 5).unwrap(),
            BoundedLine::Line(b"12345".as_slice())
        );
        assert_eq!(
            read_bounded_bytes(&mut bytes_reader, &mut buf, 5).unwrap(),
            BoundedLine::Eof
        );

        let mut str_reader = Cursor::new(b"12345");
        assert_eq!(
            read_bounded_line(&mut str_reader, 5).unwrap(),
            BoundedLine::Line("12345".to_owned())
        );
        assert_eq!(
            read_bounded_line(&mut str_reader, 5).unwrap(),
            BoundedLine::Eof
        );
    }

    #[test]
    fn one_byte_over_limit_with_and_without_newline() {
        let mut buf = Vec::new();
        let mut with_nl = Cursor::new(b"123456\n");
        assert_eq!(
            read_bounded_bytes(&mut with_nl, &mut buf, 5).unwrap(),
            BoundedLine::TooLong
        );
        assert!(buf.len() <= 7);

        let mut without_nl = Cursor::new(b"123456");
        assert_eq!(
            read_bounded_bytes(&mut without_nl, &mut buf, 5).unwrap(),
            BoundedLine::TooLong
        );
        assert!(buf.len() <= 7);

        let mut str_with_nl = Cursor::new(b"123456\n");
        assert_eq!(
            read_bounded_line(&mut str_with_nl, 5).unwrap(),
            BoundedLine::TooLong
        );

        let mut str_without_nl = Cursor::new(b"123456");
        assert_eq!(
            read_bounded_line(&mut str_without_nl, 5).unwrap(),
            BoundedLine::TooLong
        );
    }

    #[test]
    fn unbounded_input_buffers_at_most_max_plus_two() {
        let mut huge = Cursor::new(vec![b'a'; 1024]);
        let mut buf = Vec::new();
        assert_eq!(
            read_bounded_bytes(&mut huge, &mut buf, 5).unwrap(),
            BoundedLine::TooLong
        );
        assert_eq!(buf.len(), 7);
    }

    #[test]
    fn empty_eof_and_empty_line() {
        let mut empty = Cursor::new(b"");
        let mut buf = b"prior".to_vec();
        assert_eq!(
            read_bounded_bytes(&mut empty, &mut buf, 5).unwrap(),
            BoundedLine::Eof
        );
        assert_eq!(buf, b"");

        let mut empty_str = Cursor::new(b"");
        assert_eq!(
            read_bounded_line(&mut empty_str, 5).unwrap(),
            BoundedLine::Eof
        );

        let mut nl = Cursor::new(b"\n");
        assert_eq!(
            read_bounded_bytes(&mut nl, &mut buf, 0).unwrap(),
            BoundedLine::Line(b"\n".as_slice())
        );

        let mut nl_str = Cursor::new(b"\n");
        assert_eq!(
            read_bounded_line(&mut nl_str, 0).unwrap(),
            BoundedLine::Line(String::new())
        );
    }

    #[test]
    fn invalid_utf8_preserved_in_bytes_and_rejected_in_line() {
        let mut bytes_reader = Cursor::new(b"\xff\xfe\n");
        let mut buf = Vec::new();
        assert_eq!(
            read_bounded_bytes(&mut bytes_reader, &mut buf, 5).unwrap(),
            BoundedLine::Line(b"\xff\xfe\n".as_slice())
        );

        let mut str_reader = Cursor::new(b"\xff\xfe\n");
        let err = read_bounded_line(&mut str_reader, 5).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn buffer_reuse_across_multiple_lines() {
        let mut reader = Cursor::new(b"first\nsecond\n");
        let mut buf = Vec::new();
        assert_eq!(
            read_bounded_bytes(&mut reader, &mut buf, 6).unwrap(),
            BoundedLine::Line(b"first\n".as_slice())
        );
        assert_eq!(
            read_bounded_bytes(&mut reader, &mut buf, 6).unwrap(),
            BoundedLine::Line(b"second\n".as_slice())
        );
        assert_eq!(
            read_bounded_bytes(&mut reader, &mut buf, 6).unwrap(),
            BoundedLine::Eof
        );
    }
}
