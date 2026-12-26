//! Wire format between the daemon and the confined parser helper
//! (`ruvi-harness-indexer`, `docs/cartography-design.md` §1, decision 0009).
//!
//! Both directions are a sequence of frames: a `u32le` payload length, then
//! the payload. Length prefixes let each side cap a frame before reading it.
//!
//! - **stdin (daemon → helper):** one frame per blob, the raw blob bytes.
//!   End of input ends the run.
//! - **stdout (helper → daemon):** first a [`Hello`] frame, then one
//!   [`BlobResult`] frame per input frame, in input order. Both are JSON.
//!
//! The helper reads hostile source, so the daemon treats every frame as
//! untrusted: it caps each one with [`read_frame`], checks the [`Hello`], and
//! validates every symbol list with
//! [`FileSymbols::new`](super::symbol::FileSymbols::new) and every reference
//! list with [`validate_refs`](super::refs::validate_refs). A helper that dies
//! mid-run leaves the frames already written valid; the blob being parsed
//! is the one that crashed it.
//!
//! The format is internal to this workspace and versioned by
//! [`WIRE_VERSION`]. Shipping the helper on its own (decision 0009) would
//! freeze it first.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use super::ast1::{AST1_PARSER_PIN, AST1_SCHEME};
use super::refs::FileRefs;
use super::symbol::SymbolRecord;

/// Name in the [`Hello`] frame.
pub const WIRE_FORMAT: &str = "ruvi-harness-indexer";

/// Helper argument that asks for broken bodies
/// ([`StubsResult`](super::stubs::StubsResult) frames) instead of symbols.
pub const STUBS_FLAG: &str = "--stubs";

/// Helper argument that asks whether code keeps contracts: each input frame is
/// a [`ContractsAsk`](super::contracts::ContractsAsk) as JSON, and each answer
/// a [`ContractsResult`](super::contracts::ContractsResult).
pub const CONTRACTS_FLAG: &str = "--contracts";

/// Version of this framing and of the JSON messages. Any incompatible change
/// bumps it.
pub const WIRE_VERSION: u32 = 3;

/// Bytes of the little-endian length that starts every frame.
pub const FRAME_LEN_BYTES: usize = 4;

/// Largest blob the helper parses. Larger blobs are consumed unread and
/// answered with [`SkipReason::TooLarge`].
pub const MAX_BLOB_BYTES: u32 = 4 * 1024 * 1024;

/// Largest answer frame. The helper skips a file whose answer would exceed
/// it ([`SkipReason::OutputTooLarge`]); the daemon refuses a longer frame.
pub const MAX_RESULT_BYTES: u32 = 4 * 1024 * 1024;

/// First stdout frame: what the helper speaks and which hash it computes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Always [`WIRE_FORMAT`].
    pub format: String,
    /// The helper's [`WIRE_VERSION`].
    pub version: u32,
    /// Hash scheme of every symbol hash, [`AST1_SCHEME`].
    pub scheme: String,
    /// Exact parser release, [`AST1_PARSER_PIN`].
    pub parser: String,
}

impl Hello {
    /// The hello this build speaks.
    #[must_use]
    pub fn current() -> Self {
        Self {
            format: WIRE_FORMAT.to_owned(),
            version: WIRE_VERSION,
            scheme: AST1_SCHEME.to_owned(),
            parser: AST1_PARSER_PIN.to_owned(),
        }
    }

    /// Checks that a helper's hello matches this build exactly.
    ///
    /// # Errors
    ///
    /// [`WireError::Incompatible`] on any difference: hashes from another
    /// scheme or parser pin must never mix with this build's.
    pub fn check(&self) -> Result<(), WireError> {
        if *self == Self::current() {
            Ok(())
        } else {
            Err(WireError::Incompatible)
        }
    }
}

/// The helper's answer for one blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BlobResult {
    /// The blob parsed; its symbols, in source order.
    Ok {
        /// Every symbol of the file.
        symbols: Vec<SymbolRecord>,
        /// What those symbols name, and the file's imports.
        refs: FileRefs,
    },
    /// The blob yields no symbols; the daemon keeps the file's last good map.
    Skipped {
        /// Why.
        reason: SkipReason,
        /// Where the parser stopped, for [`SkipReason::ParseError`] only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<SourcePosition>,
    },
}

/// A place in a source file, both counted from 1, the column in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcePosition {
    /// Line, from 1.
    pub line: u32,
    /// Column in characters, from 1.
    pub column: u32,
}

/// Why the helper skipped a blob (fail closed, design §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// Larger than [`MAX_BLOB_BYTES`].
    TooLarge,
    /// Not UTF-8, so not Rust source.
    NotUtf8,
    /// Brackets nest deeper than the helper's pre-check allows.
    TooDeep,
    /// The parser refused the file (no error recovery).
    ParseError,
    /// A symbol breaks the per-file caps or record rules.
    InvalidSymbols,
    /// The answer would exceed [`MAX_RESULT_BYTES`].
    OutputTooLarge,
}

/// Errors reading or writing frames.
#[derive(Debug, thiserror::Error)]
pub enum WireError {
    /// The underlying stream failed.
    #[error("i/o: {0}")]
    Io(#[from] io::Error),
    /// A frame announces more bytes than the reader accepts.
    #[error("frame of {len} bytes exceeds the {max}-byte cap")]
    FrameTooLarge {
        /// Announced length.
        len: u32,
        /// Reader's cap.
        max: u32,
    },
    /// A payload does not fit the `u32` length prefix.
    #[error("payload of {0} bytes does not fit the u32 length prefix")]
    PayloadTooLong(usize),
    /// The stream ended inside a frame.
    #[error("stream ended inside a frame")]
    Truncated,
    /// A JSON frame does not decode.
    #[error("malformed message: {0}")]
    Malformed(String),
    /// The helper speaks another format, version, scheme or parser pin.
    #[error("helper is incompatible with this build")]
    Incompatible,
}

/// Writes one frame.
///
/// # Errors
///
/// [`WireError::PayloadTooLong`] or an I/O error.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), WireError> {
    let len = u32::try_from(payload.len()).map_err(|_| WireError::PayloadTooLong(payload.len()))?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(payload)?;
    Ok(())
}

/// Reads the next frame's length; `None` at a clean end of stream.
///
/// # Errors
///
/// [`WireError::Truncated`] when the stream ends inside the length, or an
/// I/O error.
pub fn read_frame_len<R: Read>(reader: &mut R) -> Result<Option<u32>, WireError> {
    let mut header = [0u8; FRAME_LEN_BYTES];
    let mut filled = 0;
    while filled < FRAME_LEN_BYTES {
        match reader.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(WireError::Truncated),
            Ok(read) => filled += read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(Some(u32::from_le_bytes(header)))
}

/// Reads a payload of `len` bytes announced by [`read_frame_len`].
///
/// # Errors
///
/// [`WireError::Truncated`] when the stream ends early, or an I/O error.
pub fn read_payload<R: Read>(reader: &mut R, len: u32) -> Result<Vec<u8>, WireError> {
    let mut payload = Vec::new();
    let read = reader.take(u64::from(len)).read_to_end(&mut payload)?;
    if read == usize::try_from(len).unwrap_or(usize::MAX) {
        Ok(payload)
    } else {
        Err(WireError::Truncated)
    }
}

/// Discards a payload of `len` bytes without buffering it.
///
/// # Errors
///
/// [`WireError::Truncated`] when the stream ends early, or an I/O error.
pub fn skip_payload<R: Read>(reader: &mut R, len: u32) -> Result<(), WireError> {
    let skipped = io::copy(&mut reader.take(u64::from(len)), &mut io::sink())?;
    if skipped == u64::from(len) {
        Ok(())
    } else {
        Err(WireError::Truncated)
    }
}

/// Reads one whole frame of at most `max` bytes; `None` at a clean end.
///
/// # Errors
///
/// [`WireError::FrameTooLarge`] before reading an oversized payload,
/// [`WireError::Truncated`], or an I/O error.
pub fn read_frame<R: Read>(reader: &mut R, max: u32) -> Result<Option<Vec<u8>>, WireError> {
    let Some(len) = read_frame_len(reader)? else {
        return Ok(None);
    };
    if len > max {
        return Err(WireError::FrameTooLarge { len, max });
    }
    read_payload(reader, len).map(Some)
}

/// Serializes a message as JSON for one frame.
///
/// # Errors
///
/// [`WireError::Malformed`] if serialization fails.
pub fn encode_json<T: Serialize>(message: &T) -> Result<Vec<u8>, WireError> {
    serde_json::to_vec(message).map_err(|err| WireError::Malformed(err.to_string()))
}

/// Decodes one JSON frame.
///
/// # Errors
///
/// [`WireError::Malformed`] for invalid JSON or a message of the wrong shape.
pub fn decode_json<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> Result<T, WireError> {
    serde_json::from_slice(payload).map_err(|err| WireError::Malformed(err.to_string()))
}
