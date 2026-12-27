//! Platform-independent capped pipe reader and sink drainer.
//!
//! Reads up to a caller-supplied byte cap from a subprocess pipe and drains any
//! remaining bytes into [`io::sink`] so the child process never stalls on a
//! full pipe buffer.

use std::io::{self, Read};

/// Reads at most `cap` bytes from `pipe` and drains any remaining bytes into
/// [`io::sink`] so the writer does not stall on a full pipe buffer.
///
/// Read and drain I/O errors are ignored so callers always receive whatever
/// prefix was captured before EOF or error.
pub fn read_capped_and_drain<R: Read>(mut pipe: R, cap: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let limit = u64::try_from(cap).unwrap_or(u64::MAX);
    let _ = pipe.by_ref().take(limit).read_to_end(&mut buf);
    let _ = io::copy(&mut pipe, &mut io::sink());
    buf
}

/// Reads at most `cap` bytes from `pipe` as lossy UTF-8 text and drains any
/// remaining bytes into [`io::sink`] so the writer does not stall on a full
/// pipe buffer.
///
/// Delegates to [`read_capped_and_drain`] and converts the captured bytes with
/// [`String::from_utf8_lossy`].
pub fn read_capped_lossy_and_drain<R: Read>(pipe: R, cap: usize) -> String {
    let bytes = read_capped_and_drain(pipe, cap);
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    struct FailingReader {
        prefix: Cursor<Vec<u8>>,
        failed: bool,
    }

    impl FailingReader {
        fn new(prefix: &[u8]) -> Self {
            Self {
                prefix: Cursor::new(prefix.to_vec()),
                failed: false,
            }
        }
    }

    impl Read for FailingReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.prefix.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            if !self.failed {
                self.failed = true;
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "simulated error"));
            }
            Ok(0)
        }
    }

    #[test]
    fn exact_cap_reads_all_bytes() {
        let mut raw_reader = Cursor::new(b"hello");
        assert_eq!(read_capped_and_drain(&mut raw_reader, 5), b"hello");
        assert_eq!(raw_reader.position(), 5);

        let mut text_reader = Cursor::new(b"hello");
        assert_eq!(read_capped_lossy_and_drain(&mut text_reader, 5), "hello");
        assert_eq!(text_reader.position(), 5);
    }

    #[test]
    fn oversized_input_truncates_and_drains_remaining_bytes() {
        let mut raw_reader = Cursor::new(b"abcdefghij");
        assert_eq!(read_capped_and_drain(&mut raw_reader, 4), b"abcd");
        assert_eq!(raw_reader.position(), 10);

        let mut text_reader = Cursor::new(b"abcdefghij");
        assert_eq!(read_capped_lossy_and_drain(&mut text_reader, 4), "abcd");
        assert_eq!(text_reader.position(), 10);
    }

    #[test]
    fn zero_cap_returns_empty_and_drains_all_bytes() {
        let mut raw_reader = Cursor::new(b"discard me");
        assert_eq!(read_capped_and_drain(&mut raw_reader, 0), b"");
        assert_eq!(raw_reader.position(), 10);

        let mut text_reader = Cursor::new(b"discard me");
        assert_eq!(read_capped_lossy_and_drain(&mut text_reader, 0), "");
        assert_eq!(text_reader.position(), 10);
    }

    #[test]
    fn empty_eof_returns_empty() {
        assert_eq!(read_capped_and_drain(Cursor::new(b""), 16), b"");
        assert_eq!(read_capped_lossy_and_drain(Cursor::new(b""), 16), "");
    }

    #[test]
    fn invalid_utf8_is_preserved_in_bytes_and_lossy_in_string() {
        let raw = b"ok-\xff\xfe-tail";
        assert_eq!(read_capped_and_drain(Cursor::new(raw), 16), raw);
        assert_eq!(
            read_capped_lossy_and_drain(Cursor::new(raw), 16),
            "ok-\u{FFFD}\u{FFFD}-tail"
        );

        let mut truncated = Cursor::new("é".as_bytes());
        assert_eq!(read_capped_and_drain(&mut truncated, 1), &[0xC3]);
        assert_eq!(truncated.position(), 2);

        let mut truncated_text = Cursor::new("é".as_bytes());
        assert_eq!(
            read_capped_lossy_and_drain(&mut truncated_text, 1),
            "\u{FFFD}"
        );
        assert_eq!(truncated_text.position(), 2);
    }

    #[test]
    fn read_errors_are_ignored_and_prefix_is_returned() {
        let reader = FailingReader::new(b"partial");
        assert_eq!(read_capped_and_drain(reader, 64), b"partial");

        let text_reader = FailingReader::new(b"partial");
        assert_eq!(read_capped_lossy_and_drain(text_reader, 64), "partial");
    }
}
